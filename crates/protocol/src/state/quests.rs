mod definition;
mod progress;
mod shops;
#[cfg(test)]
mod tests;

use std::collections::{BTreeMap, BTreeSet};

use serde_json::Value;

use super::{
    inventory::{Inventory, Place},
    world::World,
};
use crate::{FactionId, ItemId, QuestId, diagnostic::RowErrors, flex};
pub use definition::QuestDefinition;
use progress::Progress;
pub use shops::{Listing, OpenShop, Purchase, PurchaseError};

#[derive(Debug, Default)]
pub struct Quests {
    definitions: BTreeMap<QuestId, QuestDefinition>,
    accepted: BTreeSet<QuestId>,
    progress: Progress,
    shop: Option<OpenShop>,
    orders: shops::Orders,
}

pub use crate::model::quests::{Cadence, History, QuestStatus as Status, RewardKind};

fn int(value: &Value) -> Option<i64> {
    match value {
        Value::Number(n) => n.as_i64().or_else(|| flex::int(value).ok()),
        Value::String(s) => s.trim().parse().ok(),
        _ => None,
    }
}

fn flag(value: &Value) -> bool {
    !value.is_null() && flex::bool(value).unwrap_or(false)
}

fn rows(value: &Value) -> impl Iterator<Item = &Value> {
    value
        .as_array()
        .into_iter()
        .flatten()
        .chain(value.as_object().into_iter().flat_map(|map| map.values()))
}

// Avatar.getItemByID also checks house and loaded bank items. Quest turn-ins
// use the carried item tree instead.
fn owned_quantity(inventory: &Inventory, id: ItemId) -> Option<i64> {
    [Place::Bag, Place::House, Place::Temp, Place::Bank]
        .into_iter()
        .find_map(|place| inventory.get(place)?.by_id(id).next())
        .map(|item| item.qty)
}

// Game.updateuoPref stores the blocked invitations as set bits in ia1.
fn social_bit(key: &str) -> Option<i64> {
    Some(match key {
        "bGoto" => 4,
        "bFriend" => 7,
        "bParty" => 8,
        "bGuild" => 9,
        "bWhisper" => 10,
        "bDuel" => 13,
        _ => return None,
    })
}

pub fn observes(cmd: &str) -> bool {
    handler(cmd).is_some()
}

type Handler = fn(&mut Quests, &Value);

fn handler(cmd: &str) -> Option<Handler> {
    Some(match cmd {
        "initUserData" => |q, body| q.progress.load(&body["data"]),
        "loadInventoryBig" | "loadFactions" => {
            |q, body| q.progress.load_factions(&body["factions"])
        }
        "getQuests" | "getQuests2" => Quests::definitions,
        "acceptQuest" => |q, body| q.verdict(body, true),
        "ccqr" => |q, body| q.verdict(body, false),
        "updateQuest" => |q, body| {
            if let (Some(slot), Some(value)) = (int(&body["iIndex"]), int(&body["iValue"])) {
                q.progress.update(slot, value);
            }
        },
        "setAchievement" => |q, body| q.progress.set_achievement(body),
        "addFaction" => |q, body| q.progress.add_faction(&body["faction"]),
        "addGoldExp" => |q, body| {
            if let (Some(id), Some(rep)) = (int(&body["FactionID"]), int(&body["iRep"])) {
                q.progress.gain_rep(FactionId(id), rep);
            }
        },
        "CatchResult" => |q, body| {
            if let Some(rep) = int(&body["catchResult"]["myRep"]) {
                q.progress.gain_rep(FactionId(20), rep);
            }
        },
        "loadShop" => Quests::load_shop,
        "moveToArea" => |q, _| {
            q.close_shop(None);
        },
        _ => return None,
    })
}

impl Quests {
    pub fn apply(&mut self, cmd: &str, body: &Value) {
        if let Some(update) = handler(cmd) {
            update(self, body);
        }
    }

    pub fn social_preference(&self, key: &str) -> Option<bool> {
        let bit = social_bit(key)?;
        Some(!self.progress.achievement("ia1", bit).unwrap_or(false))
    }

    pub(super) fn set_preference(&mut self, key: &str, enabled: bool) {
        if let Some(bit) = social_bit(key) {
            self.progress.set_flag("ia1", bit, !enabled);
        }
    }

    pub fn access_level(&self) -> Option<i64> {
        self.progress.access_level
    }

    pub fn value(&self, slot: i64) -> Option<i64> {
        self.progress.value(slot)
    }

    pub fn achievement(&self, field: &str, bit: i64) -> Option<bool> {
        self.progress.achievement(field, bit)
    }

    pub fn factions(&self) -> &[Value] {
        &self.progress.factions
    }

    pub fn faction(&self, id: FactionId) -> Option<&Value> {
        self.progress.faction(id)
    }

    fn definitions(&mut self, body: &Value) {
        let mut errors = RowErrors::new("getQuests");
        match &body["quests"] {
            Value::Object(quests) => {
                for (key, data) in quests {
                    if let Ok(id) = key.parse() {
                        self.learn(QuestId(id), data, &mut errors);
                    } else {
                        errors.record("invalid quest key", data);
                    }
                }
            }
            Value::Array(quests) => {
                for data in quests {
                    if let Some(id) = int(&data["QuestID"]) {
                        self.learn(QuestId(id), data, &mut errors);
                    } else {
                        errors.record("invalid QuestID", data);
                    }
                }
            }
            _ => {}
        }
    }

    fn learn(&mut self, id: QuestId, data: &Value, errors: &mut RowErrors) {
        if self.definitions.get(&id).is_some_and(|q| !q.dynamic) {
            return;
        }
        if let Some(quest) = QuestDefinition::parse(id, data) {
            if matches!(
                data["status"].as_str(),
                Some(QuestDefinition::IN_PROGRESS | QuestDefinition::READY_TO_TURN_IN)
            ) {
                self.accepted.insert(id);
            }
            self.definitions.insert(id, quest);
        } else {
            errors.record(format_args!("invalid quest {id}"), data);
        }
    }

    fn verdict(&mut self, body: &Value, accepting: bool) {
        let Some(id) = int(&body["QuestID"]).filter(|&id| id > 0).map(QuestId) else {
            return;
        };
        let Ok(success) = flex::bool(&body["bSuccess"]) else {
            return;
        };
        if accepting && success {
            self.accepted.insert(id);
        } else if accepting || success {
            self.accepted.remove(&id);
        }
    }

    pub fn get(&self, id: QuestId) -> Option<&QuestDefinition> {
        self.definitions.get(&id)
    }

    pub fn loaded(&self) -> impl ExactSizeIterator<Item = &QuestDefinition> {
        self.definitions.values()
    }

    pub fn loaded_in_range(&self, start: QuestId, end: QuestId) -> bool {
        start <= end && self.definitions.range(start..=end).next().is_some()
    }

    pub fn accepted(&self, id: QuestId) -> bool {
        self.accepted.contains(&id)
    }

    pub fn accepted_quests(&self) -> impl Iterator<Item = &QuestDefinition> {
        self.accepted.iter().filter_map(|id| self.get(*id))
    }

    pub fn abandon(&mut self, id: QuestId) -> bool {
        self.accepted.remove(&id)
    }

    pub fn history(&self, quest: &QuestDefinition) -> History {
        History {
            completed: quest
                .record
                .is_some_and(|(slot, value)| self.progress.value(slot).is_some_and(|v| v >= value)),
            on_cooldown: quest.period.as_ref().is_some_and(|(field, index)| {
                self.progress.achievement(field, *index) == Some(true)
            }),
        }
    }

    pub fn fake_complete(&mut self, id: QuestId) -> bool {
        let Some((slot, value)) = self.get(id).and_then(|quest| quest.record) else {
            return false;
        };
        let Some(reached) = self.progress.value(slot) else {
            return false;
        };
        if reached < 0 || value > 35 {
            return false;
        }
        if reached < value {
            self.progress.update(slot, value);
        }
        true
    }

    pub fn status(&self, quest: &QuestDefinition, inventory: &Inventory, world: &World) -> Status {
        if self.accepted(quest.id) {
            Status::InProgress
        } else {
            self.availability(quest, inventory, world)
        }
    }

    pub fn availability(
        &self,
        quest: &QuestDefinition,
        inventory: &Inventory,
        world: &World,
    ) -> Status {
        let progress = &self.progress;
        let reached = quest
            .record
            .and_then(|(slot, required)| Some((progress.value(slot)?, required)));
        if quest.once && reached.is_some_and(|(value, required)| value >= required) {
            return Status::Done;
        }
        if let Some((field, index)) = &quest.period {
            match progress.achievement(field, *index) {
                Some(true) => return Status::WaitingForReset,
                None => return Status::Locked,
                Some(false) => {}
            }
        }
        if quest.once && quest.record.is_none()
            || reached.is_some_and(|(value, required)| value < required - 1)
            || quest.member && world.character.member != Some(true)
            || quest.email && !progress.activated
            || quest.level > i64::from(world.me().and_then(|me| me.level).unwrap_or(0))
            || quest
                .class
                .is_some_and(|(id, points)| owned_quantity(inventory, id).unwrap_or(-1) < points)
            || quest
                .faction
                .is_some_and(|(id, rep)| progress.reputation(id) < rep)
            || quest
                .required
                .iter()
                .any(|need| inventory.held_quantity(need.id().0) < i64::from(need.quantity))
        {
            Status::Locked
        } else {
            Status::Available
        }
    }

    pub fn max_turn_ins(&self, quest: &QuestDefinition, inventory: &Inventory) -> i64 {
        let held = self.turn_ins_held(quest, inventory).unwrap_or(1);
        if quest.once || quest.period.is_some() {
            held.min(1)
        } else {
            held
        }
    }

    /// Number of complete sets before quest limits, or None for a quest without items.
    pub fn turn_ins_held(&self, quest: &QuestDefinition, inventory: &Inventory) -> Option<i64> {
        let mut most = 250;
        for need in &quest.requirements {
            let Some(item) = inventory.tree_item(need.id()) else {
                return Some(0);
            };
            // Avatar.isItemEquipped checks the first match even when invTree holds a later stack.
            if item.qty < i64::from(need.quantity)
                || inventory
                    .held(need.id())
                    .is_some_and(|held| held.flag("bEquip"))
            {
                return Some(0);
            }
            most = most.min(item.qty / i64::from(need.quantity));
        }
        (!quest.requirements.is_empty()).then_some(most)
    }
}
