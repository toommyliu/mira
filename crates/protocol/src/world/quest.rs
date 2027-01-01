use std::collections::BTreeMap;

use serde_json::Value;

use super::{Checked, Events, Fields, Item, World, WorldEvent, rows};
use crate::{FactionId, ItemId, QuestId, flex};

#[derive(Debug)]
pub struct Quest {
    pub id: QuestId,
    pub name: String,
    pub description: String,
    pub end_text: String,
    pub turn_in: Vec<Item>,
    pub required: Vec<Item>,
    pub rewards: Rewards,
    pub slot: i32,
    pub value: i32,
    pub once: bool,
    pub meta: String,
    pub staff: bool,
    pub guild: bool,
    pub field: String,
    pub index: i32,
    pub faction: Option<FactionId>,
    pub required_rep: u32,
    pub required_cp: u32,
    pub class: Option<ItemId>,
    pub level: u32,
    pub member: bool,
    pub gold: u64,
    pub exp: u64,
}

#[derive(Debug)]
pub struct Reward {
    pub id: ItemId,
    pub qty: u32,
    pub rate: f64,
    pub kind: i32,
}

#[derive(Debug, Default)]
pub struct Rewards {
    pub entries: Vec<Reward>,
    pub guaranteed: Vec<Item>,
    pub chosen: Vec<Item>,
    pub rolled: Vec<Item>,
    pub random: Vec<Item>,
}

fn requirements(
    data: &Value,
    amounts: &'static str,
    metadata: &'static str,
    out: &mut Events,
) -> Vec<Item> {
    let mut items = Vec::new();
    rows(data, amounts, out, |key, row, _| {
        let id = Item::id(row, key)?;
        let details = &data[metadata][id.to_string()];
        let mut item = Item::read(if details.is_object() { details } else { row }, Some(id.0))?;
        item.qty = row.num("iQty")?.unwrap_or(1);
        items.push(item);
        Ok(())
    });
    items
}

impl Quest {
    fn read(key: Option<i64>, data: &Value, out: &mut Events) -> Checked<Self> {
        let id = QuestId(
            data.num("QuestID")?
                .or(key)
                .filter(|&id| id > 0)
                .ok_or("QuestID")?,
        );
        let mut rewards = Rewards::default();
        rows(data, "reward", out, |key, row, _| {
            rewards.entries.push(Reward {
                id: Item::id(row, key)?,
                qty: row.num("iQty")?.unwrap_or(1),
                rate: flex::opt_float(&row["iRate"])
                    .map_err(|_| "iRate")?
                    .unwrap_or(0.0),
                kind: row.num("iType")?.unwrap_or(0),
            });
            Ok(())
        });
        for (key, group) in [
            ("itemsS", &mut rewards.guaranteed),
            ("itemsC", &mut rewards.chosen),
            ("itemsR", &mut rewards.rolled),
            ("itemsrand", &mut rewards.random),
        ] {
            rows(&data["oRewards"], key, out, |id, row, _| {
                group.push(Item::read(row, id)?);
                Ok(())
            });
        }
        Ok(Self {
            id,
            name: data.text("sName").into(),
            description: data.text("sDesc").into(),
            end_text: data.text("sEndText").into(),
            turn_in: requirements(data, "turnin", "oItems", out),
            required: requirements(data, "reqd", "oReqd", out),
            rewards,
            slot: data.num("iSlot")?.unwrap_or(-1),
            value: data.num("iValue")?.unwrap_or(0),
            once: data.flag("bOnce")?.unwrap_or(false),
            meta: data.text("sMeta").into(),
            staff: data.flag("bStaff")?.unwrap_or(false),
            guild: data.flag("bGuild")?.unwrap_or(false),
            field: data.text("sField").into(),
            index: data.num("iIndex")?.unwrap_or(-1),
            faction: data.num("FactionID")?.map(FactionId),
            required_rep: data.num("iReqRep")?.unwrap_or(0),
            required_cp: data.num("iReqCP")?.unwrap_or(0),
            class: data.num("iClass")?.filter(|&n| n > 0).map(ItemId),
            level: data.num("iLvl")?.unwrap_or(0),
            member: data.flag("bUpg")?.unwrap_or(false),
            gold: data.num("iGold")?.unwrap_or(0),
            exp: data.num("iExp")?.unwrap_or(0),
        })
    }
}

#[derive(Default)]
pub struct QuestProgress {
    pub strings: BTreeMap<u32, String>,
    pub achievements: BTreeMap<String, u32>,
}

impl QuestProgress {
    pub fn value(&self, slot: u32) -> Option<u32> {
        self.strings
            .get(&(slot / 100))?
            .chars()
            .nth((slot % 100) as usize)?
            .to_digit(36)
    }

    /// The game's getQuestValue returns -1 when progress is unknown.
    pub fn game_value(&self, slot: impl TryInto<u32>) -> i32 {
        slot.try_into()
            .ok()
            .and_then(|slot| self.value(slot))
            .map_or(-1, |value| value as i32)
    }

    pub fn achievement(&self, field: &str, index: u32) -> bool {
        index < 32
            && self
                .achievements
                .get(field)
                .is_some_and(|bits| bits & (1 << index) != 0)
    }

    pub(super) fn load(&mut self, data: &Value) {
        for (key, value) in data.as_object().into_iter().flatten() {
            if let Some(suffix) = key.strip_prefix("strQuests") {
                let page = if suffix.is_empty() {
                    Some(0)
                } else {
                    suffix.parse::<u32>().ok().and_then(|n| n.checked_sub(1))
                };
                if let (Some(page), Some(s)) = (page, value.as_str())
                    && s.bytes().all(|c| c.is_ascii_alphanumeric())
                {
                    self.strings.insert(page, s.into());
                }
            } else if matches!(key.get(..2), Some("ia" | "iq" | "id" | "iw" | "im"))
                && key[2..].parse::<u32>().is_ok()
                && let Ok(bits) = flex::int::<_, i64>(value)
            {
                self.achievements.insert(key.clone(), bits as u32);
            }
        }
    }

    fn update(&mut self, slot: u32, value: i64) {
        let string = self.strings.entry(slot / 100).or_default();
        let index = (slot % 100) as usize;
        let ch = u32::try_from(value)
            .ok()
            .and_then(|n| char::from_digit(n, 36))
            .unwrap_or('0')
            .to_ascii_uppercase();
        while string.len() <= index {
            string.push('0');
        }
        string.replace_range(index..=index, ch.encode_utf8(&mut [0; 4]));
    }
}

impl World {
    pub(super) fn quest_update(&mut self, cmd: &str, data: &Value, out: &mut Events) -> Checked {
        match cmd {
            "getQuests" | "getQuests2" => rows(data, "quests", out, |key, row, out| {
                let quest = Quest::read(key, row, out)?;
                self.quests.insert(quest.id, quest);
                Ok(())
            }),
            "acceptQuest" if data.flag("bSuccess")? == Some(true) => {
                let id = QuestId(data.required("QuestID")?);
                if self.accepted_quests.insert(id) {
                    out.push(WorldEvent::QuestAccepted(id));
                }
            }
            "ccqr" => {
                let id = QuestId(data.required("QuestID")?);
                let success = data.flag("bSuccess")?.ok_or("bSuccess")?;
                if success {
                    self.accepted_quests.remove(&id);
                }
                out.push(WorldEvent::QuestComplete {
                    id,
                    success,
                    message: data.text("msg").into(),
                });
            }
            "updateQuest" => self
                .progress
                .update(data.required("iIndex")?, data.required("iValue")?),
            "setAchievement" => {
                let field = data["field"].as_str().ok_or("field")?;
                let mask = 1u32.checked_shl(data.required("index")?).ok_or("index")?;
                let value = data.flag("value")?.ok_or("value")?;
                let bits = self.progress.achievements.entry(field.into()).or_default();
                if value {
                    *bits |= mask;
                } else {
                    *bits &= !mask;
                }
            }
            _ => {}
        }
        Ok(())
    }
}
