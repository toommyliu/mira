use std::collections::HashMap;

use serde_json::Value;

use crate::{
    Cadence, History, ItemCount, Quest, QuestReward, QuestStatus, RewardKind, World,
    world::{Field, rows},
};

#[derive(Debug, Default)]
pub struct Progress {
    slots: [String; 8],
    achievements: HashMap<String, u32>,
}

impl Progress {
    pub(crate) fn read(data: &Value) -> Self {
        let mut progress = Self::default();
        for (key, value) in data.as_object().into_iter().flatten() {
            if let Some(suffix) = key.strip_prefix("strQuests") {
                let group = if suffix.is_empty() {
                    Some(0)
                } else {
                    suffix.parse::<usize>().ok().and_then(|i| i.checked_sub(1))
                };
                if let Some(slot) = group.and_then(|i| progress.slots.get_mut(i)) {
                    *slot = value
                        .text()
                        .chars()
                        .take(100)
                        .map(|c| if c.is_ascii_alphanumeric() { c } else { '0' })
                        .collect();
                }
            } else if key.len() == 3
                && key.starts_with('i')
                && key.ends_with(|c: char| c.is_ascii_digit())
                && let Some(n) = value.number()
            {
                progress.achievements.insert(key.clone(), n as i64 as u32);
            }
        }
        progress
    }

    pub fn value(&self, slot: i32) -> Option<i32> {
        let index = usize::try_from(slot).ok()?;
        let digit = *self.slots.get(index / 100)?.as_bytes().get(index % 100)?;
        Some(char::from(digit).to_digit(36)? as i32)
    }

    pub fn update(&mut self, slot: i32, value: i32) {
        let Ok(index) = usize::try_from(slot) else {
            return;
        };
        let Some(s) = self.slots.get_mut(index / 100) else {
            return;
        };
        let pos = index % 100;
        let digit = char::from_digit(value as u32, 36)
            .unwrap_or('0')
            .to_ascii_uppercase();
        if s.len() <= pos {
            s.extend(std::iter::repeat_n('0', pos - s.len()));
            s.push(digit);
        } else {
            s.replace_range(pos..=pos, &digit.to_string());
        }
    }

    pub fn achievement(&self, field: &str, bit: i32) -> bool {
        (0..32).contains(&bit)
            && self
                .achievements
                .get(field)
                .is_some_and(|flags| flags & (1 << bit) != 0)
    }

    fn set_achievement(&mut self, field: &str, bit: i32, on: bool) {
        if !field.is_empty() && (0..32).contains(&bit) {
            let flags = self.achievements.entry(field.to_owned()).or_default();
            if on {
                *flags |= 1 << bit;
            } else {
                *flags &= !(1 << bit);
            }
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct QuestRules {
    pub required: Vec<ItemCount>,
    pub period: String,
    pub index: i32,
    pub member: bool,
    pub level: i32,
    class: i32,
    cp: i32,
    faction: i32,
    rep: i32,
}

fn needs(list: &Value, info: &Value) -> Vec<ItemCount> {
    rows(list)
        .filter_map(|(key, v)| {
            let mut item = ItemCount::read(key, v)?;
            if item.name.is_empty() {
                item.name = metadata(info, item.item_id)["sName"].text().into();
            }
            Some(item)
        })
        .collect()
}

fn metadata(info: &Value, id: i32) -> &Value {
    rows(info)
        .find(|(k, v)| v["ItemID"].int().or(*k) == Some(id))
        .map_or(&Value::Null, |(_, v)| v)
}

impl RewardKind {
    pub fn group(self) -> &'static str {
        match self {
            Self::Guaranteed => "itemsS",
            Self::Choice => "itemsC",
            Self::Roll => "itemsR",
            Self::Random => "itemsrand",
        }
    }
}

impl Quest {
    fn read((key, v): (Option<i32>, &Value)) -> Option<Self> {
        let id = v["QuestID"].int().or(key).filter(|id| *id > 0)?;
        let period = v["sField"].text();
        let mut required = needs(&v["reqd"], &v["oReqd"]);
        if required.is_empty() {
            required = needs(&v["oReqd"], &Value::Null);
        }
        let mut requirements = needs(&v["turnin"], &v["oItems"]);
        for item in &mut requirements {
            if item.name.is_empty() {
                item.name = metadata(&v["oReqd"], item.item_id)["sName"].text().into();
            }
        }
        let mut rewards = Vec::new();
        for kind in [
            RewardKind::Guaranteed,
            RewardKind::Choice,
            RewardKind::Roll,
            RewardKind::Random,
        ] {
            let items = &v["oRewards"][kind.group()];
            let count = rows(items).count();
            for (key, row) in rows(items) {
                let Some(item) = ItemCount::read(key, row) else {
                    continue;
                };
                let rate = metadata(&v["reward"], item.item_id)["iRate"].number();
                let drop_chance = if kind == RewardKind::Random {
                    100. / count as f64
                } else {
                    rate.unwrap_or(100.)
                };
                rewards.push(QuestReward {
                    item,
                    kind,
                    max_stack: row["iStk"].n().max(1),
                    drop_chance,
                });
            }
        }
        Some(Self {
            id,
            name: v["sName"].text().into(),
            once: v["bOnce"].flag(),
            slot: v["iSlot"].int().filter(|s| *s >= 0),
            value: v["iValue"].int().filter(|s| *s > 0),
            status: QuestStatus::Available,
            cadence: match period {
                "" => Cadence::None,
                "im0" => Cadence::Monthly,
                "iw0" => Cadence::Weekly,
                _ => Cadence::Daily,
            },
            requirements,
            rewards,
            rules: QuestRules {
                required,
                period: period.into(),
                index: v["iIndex"].n(),
                member: v["bUpg"].flag(),
                level: v["iLvl"].n(),
                class: v["iClass"].n(),
                cp: v["iReqCP"].n(),
                faction: v["FactionID"].n(),
                rep: v["iReqRep"].n(),
            },
        })
    }
}

impl World {
    pub(crate) fn quest_packet(&mut self, cmd: &str, row: &Value) {
        let id = row["QuestID"].n();
        match cmd {
            "getQuests" => {
                for quest in rows(&row["quests"]).filter_map(Quest::read) {
                    if let Some(i) = self.quests.iter().position(|q| q.id == quest.id) {
                        self.quests[i] = quest;
                    } else {
                        self.quests.push(quest);
                    }
                }
            }
            "acceptQuest" if id > 0 && row["bSuccess"].flag() => {
                self.accepted.insert(id);
            }
            "ccqr" if id > 0 && row["bSuccess"].flag() => {
                self.accepted.remove(&id);
                if let Some(quest) = self.quests.iter().find(|q| q.id == id) {
                    if let Some((slot, goal)) = quest.slot.zip(quest.value)
                        && self.progress.value(slot).unwrap_or_default() < goal
                    {
                        self.progress.update(slot, goal);
                    }
                    self.progress
                        .set_achievement(&quest.rules.period, quest.rules.index, true);
                }
            }
            "updateQuest" => {
                if let (Some(slot), Some(value)) = (row["iIndex"].int(), row["iValue"].int()) {
                    self.progress.update(slot, value);
                }
            }
            "setAchievement" => self.progress.set_achievement(
                row["field"].text(),
                row["index"].n(),
                row["value"].flag(),
            ),
            _ => {}
        }
    }

    pub fn history(&self, quest: &Quest) -> History {
        let rules = &quest.rules;
        History {
            completed: quest
                .slot
                .and_then(|s| self.progress.value(s))
                .zip(quest.value)
                .is_some_and(|(v, goal)| v >= goal),
            on_cooldown: self.progress.achievement(&rules.period, rules.index),
        }
    }

    pub fn quest_status(&self, quest: &Quest) -> QuestStatus {
        if self.accepted.contains(&quest.id) {
            return QuestStatus::InProgress;
        }
        let history = self.history(quest);
        if quest.once && history.completed {
            return QuestStatus::Done;
        }
        if history.on_cooldown {
            return QuestStatus::WaitingForReset;
        }
        let r = &quest.rules;
        if (r.member && !self.member)
            || r.level > self.me.level as i32
            || quest
                .slot
                .zip(quest.value)
                .is_some_and(|(s, v)| self.progress.value(s).unwrap_or_default() < v - 1)
            || (r.faction > 1 && self.reputation(r.faction) < r.rep)
            || (r.class > 0 && !self.inventory.has_class(r.class, r.cp))
            || r.required.iter().any(|i| {
                self.inventory.quantity(i.item_id) < i.quantity
                    && !self.inventory.has_class(i.item_id, i.quantity)
            })
        {
            QuestStatus::Locked
        } else {
            QuestStatus::Available
        }
    }

    pub fn quest(&self, id: i32) -> Option<Quest> {
        let mut quest = self.quests.iter().find(|q| q.id == id)?.clone();
        quest.status = self.quest_status(&quest);
        Some(quest)
    }

    pub fn turn_ins(&self, quest: &Quest) -> i32 {
        let limit = if quest.once || quest.cadence != Cadence::None || quest.requirements.is_empty()
        {
            1
        } else {
            250
        };
        quest.requirements.iter().fold(limit, |max, item| {
            if self
                .inventory
                .items
                .iter()
                .any(|i| i.item_id == item.item_id && i.equipped)
            {
                0
            } else {
                max.min(self.inventory.quantity(item.item_id) / item.quantity.max(1))
            }
        })
    }
}
