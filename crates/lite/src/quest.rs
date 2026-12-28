use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;

use mira_protocol::{FactionId, ItemId, QuestId, flex};
use serde::{Deserialize, Deserializer, Serialize};
use serde_json::Value;

use crate::faction::Faction;
use crate::inventory::{Item, TempItem};
use crate::player::Me;

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Quest {
    pub id: QuestId,
    pub name: String,
    pub description: String,
    pub end_text: String,
    pub turn_in: Vec<QuestItem>,
    pub required: Vec<QuestItem>,
    pub rewards: Vec<QuestReward>,
    pub once: bool,
    pub slot: i64,
    pub value: i64,
    pub period: Option<QuestPeriod>,
    pub member: bool,
    pub level: i64,
    pub class: Option<ItemId>,
    pub required_cp: i64,
    pub faction: Option<FactionId>,
    pub required_rep: i64,
    pub gold: i64,
    pub exp: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct QuestItem {
    pub id: ItemId,
    pub name: String,
    pub qty: u32,
    pub max_stack: u32,
    pub temp: bool,
    pub description: String,
    pub kind: String,
    pub member: bool,
    pub coins: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct QuestReward {
    pub id: ItemId,
    pub name: String,
    pub qty: u32,
    pub max_stack: u32,
    pub temp: bool,
    pub description: String,
    pub kind: String,
    pub member: bool,
    pub coins: bool,
    pub chance: f64,
    pub reward_kind: RewardKind,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum RewardKind {
    #[default]
    Always,
    Rolled,
    Chosen,
    Random,
    Other(i64),
}

impl<'de> Deserialize<'de> for RewardKind {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        Ok(match flex::opt_int::<_, i64>(d)? {
            None | Some(0) => RewardKind::Always,
            Some(1) => RewardKind::Rolled,
            Some(2) => RewardKind::Chosen,
            Some(3) => RewardKind::Random,
            Some(n) => RewardKind::Other(n),
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct QuestPeriod {
    pub field: String,
    pub index: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum QuestStatus {
    Done,
    DoneThisPeriod,
    Locked,
    Available,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum TurnInError {
    #[error("{quest} needs {need} {name}, and {have} are held")]
    MissingItem {
        quest: String,
        id: ItemId,
        name: String,
        need: u32,
        have: u32,
    },
    #[error("{name} is equipped and can't be turned in")]
    Equipped { id: ItemId, name: String },
}

#[derive(Clone, Copy)]
pub struct Held<'a> {
    pub items: &'a [Item],
    pub temp: &'a [TempItem],
}

impl Held<'_> {
    pub fn qty(self, id: ItemId) -> Option<u32> {
        self.items
            .iter()
            .find(|i| i.id == id)
            .map(|i| i.qty)
            .or_else(|| self.temp.iter().find(|i| i.id == id).map(|i| i.qty))
    }
}

pub fn status(quest: &Quest, me: &Me, held: Held, factions: &[Faction]) -> QuestStatus {
    let value = |slot| me.quests.slot_value(slot);
    if quest.once && (quest.slot < 0 || value(quest.slot) >= quest.value) {
        return QuestStatus::Done;
    }
    let period_used = quest.period.as_ref().is_some_and(|period| {
        let bit = u32::try_from(period.index).ok();
        bit.and_then(|bit| me.quests.achievement(&period.field, bit)) != Some(false)
    });
    if period_used {
        return QuestStatus::DoneThisPeriod;
    }
    let locked = (quest.member && !me.member)
        || (quest.slot >= 0 && value(quest.slot) < quest.value - 1)
        || quest.level > i64::from(me.level)
        || quest
            .class
            .is_some_and(|class| held.qty(class).map_or(-1, i64::from) < quest.required_cp)
        || quest.faction.is_some_and(|faction| {
            let rep = factions
                .iter()
                .find(|f| f.id == faction)
                .map_or(0, |f| f.rep);
            i64::from(rep) < quest.required_rep
        })
        || quest
            .required
            .iter()
            .any(|need| held.qty(need.id).is_none_or(|qty| qty < need.qty));
    if locked {
        QuestStatus::Locked
    } else {
        QuestStatus::Available
    }
}

pub fn turn_in_limit(quest: &Quest, held: Held) -> Result<u32, TurnInError> {
    let mut most = MAX_TURN_INS;
    for need in &quest.turn_in {
        let have = held.qty(need.id).unwrap_or(0);
        if have < need.qty {
            return Err(TurnInError::MissingItem {
                quest: quest.name.clone(),
                id: need.id,
                name: need.name.clone(),
                need: need.qty,
                have,
            });
        }
        if held.items.iter().any(|i| i.id == need.id && i.equipped) {
            return Err(TurnInError::Equipped {
                id: need.id,
                name: need.name.clone(),
            });
        }
        most = most.min(have / need.qty.max(1));
    }
    let repeatable = !quest.once && quest.period.is_none() && !quest.turn_in.is_empty();
    Ok(if repeatable { most } else { 1 })
}

const MAX_TURN_INS: u32 = 250;

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct QuestProgress {
    strings: BTreeMap<usize, String>,
    achievements: BTreeMap<String, i64>,
}

fn quest_page(key: &str) -> Option<usize> {
    if key == "strQuests" {
        return Some(0);
    }
    let suffix = key.strip_prefix("strQuests")?;
    let page: usize = suffix.parse().ok()?;
    (page >= 2).then(|| page - 1)
}

fn is_achievement_field(key: &str) -> bool {
    let bytes = key.as_bytes();
    bytes.len() >= 3
        && bytes[0] == b'i'
        && bytes[1].is_ascii_lowercase()
        && bytes[2..].iter().all(u8::is_ascii_digit)
}

impl QuestProgress {
    pub fn slot_value(&self, slot: i64) -> i64 {
        let Ok(slot) = usize::try_from(slot) else {
            return -1;
        };
        let Some(string) = self.strings.get(&(slot / 100)) else {
            return -1;
        };
        string
            .chars()
            .nth(slot % 100)
            .and_then(|c| c.to_digit(36))
            .map_or(0, i64::from)
    }

    pub fn achievement(&self, field: &str, bit: u32) -> Option<bool> {
        if bit > 31 {
            return None;
        }
        Some(self.achievements.get(field)? & (1i64 << bit) != 0)
    }

    pub fn from_user_data(data: &serde_json::Map<String, Value>) -> QuestProgress {
        let mut strings = BTreeMap::new();
        let mut achievements = BTreeMap::new();
        for (key, value) in data {
            if let Some(page) = quest_page(key) {
                if let Some(text) = value.as_str() {
                    strings.insert(page, text.to_owned());
                }
            } else if is_achievement_field(key)
                && let Ok(flags) = flex::int::<_, i64>(value.clone())
            {
                achievements.insert(key.clone(), flags);
            }
        }
        QuestProgress {
            strings,
            achievements,
        }
    }

    pub fn update(&mut self, update: &QuestUpdate) {
        let page = (update.slot / 100) as usize;
        let at = (update.slot % 100) as usize;
        let digit = u32::try_from(update.value)
            .ok()
            .and_then(|value| char::from_digit(value, 36))
            .map_or('0', |c| c.to_ascii_uppercase());
        let string = self.strings.entry(page).or_default();
        let mut chars: Vec<char> = string.chars().collect();
        if chars.len() <= at {
            chars.resize(at + 1, '0');
        }
        chars[at] = digit;
        *string = chars.into_iter().collect();
    }

    pub fn set_achievement(&mut self, update: &AchievementUpdate) {
        let (bit, value) = (update.index, update.value);
        if bit > 31 || value > 1 {
            return;
        }
        let flags = self.achievements.entry(update.field.clone()).or_insert(0);
        if value == 1 {
            *flags |= 1i64 << bit;
        } else {
            *flags &= !(1i64 << bit);
        }
    }
}

#[derive(Deserialize)]
pub struct QuestUpdate {
    #[serde(rename = "iIndex", deserialize_with = "flex::int")]
    slot: u32,
    #[serde(rename = "iValue", deserialize_with = "flex::int")]
    value: i64,
}

#[derive(Deserialize)]
pub struct AchievementUpdate {
    field: String,
    #[serde(deserialize_with = "flex::int")]
    index: u32,
    #[serde(deserialize_with = "flex::int")]
    value: u8,
}

#[derive(Deserialize)]
pub struct QuestList {
    #[serde(default)]
    quests: BTreeMap<String, Value>,
}

impl QuestList {
    pub fn ids(&self) -> Vec<QuestId> {
        self.quests
            .keys()
            .filter_map(|key| key.parse().ok())
            .map(QuestId)
            .collect()
    }
}

pub fn learn(quests: &mut Arc<BTreeMap<QuestId, Quest>>, list: QuestList) -> Vec<String> {
    let mut errors = Vec::new();
    for (key, value) in list.quests {
        match parse(&key, value) {
            Ok(quest) if !quests.contains_key(&quest.id) => {
                Arc::make_mut(quests).insert(quest.id, quest);
            }
            Ok(_) => {}
            Err(e) => errors.push(format!("quest {key}: {e}")),
        }
    }
    errors
}

fn parse(key: &str, value: Value) -> Result<Quest, serde_json::Error> {
    let data: QuestData = serde_json::from_value(value)?;
    let id = match data.id {
        Some(id) => id,
        None => QuestId(
            key.parse()
                .map_err(|_| serde::de::Error::custom(format!("quest {key:?} has no QuestID")))?,
        ),
    };
    let mut metadata = HashMap::new();
    for items in [
        &data.turn_in_items,
        &data.required_items,
        &data.reward_items,
    ] {
        collect_items(items, &mut metadata);
    }
    let unknown = QuestItemData::default();
    let meta = |id: ItemId| metadata.get(&id).unwrap_or(&unknown);
    let item = |need: Need| -> Option<QuestItem> {
        let qty = u32::try_from(need.qty).ok().filter(|&qty| qty > 0)?;
        let meta = meta(need.id);
        Some(QuestItem {
            id: need.id,
            name: meta.name.clone(),
            qty,
            max_stack: meta.max_stack,
            temp: meta.temp,
            description: meta.description.clone(),
            kind: meta.kind.clone(),
            member: meta.member,
            coins: meta.coins,
        })
    };
    let required = if !data.reqd.is_empty() {
        data.reqd.into_iter().filter_map(item).collect()
    } else {
        flex::keyed_rows(&data.required_items)
            .into_iter()
            .filter_map(|(row_key, row)| {
                let req = RequiredRow::deserialize(row).ok()?;
                let id = req.id.or(row_key.map(ItemId))?;
                item(Need {
                    id,
                    qty: req.qty.unwrap_or(1),
                })
            })
            .collect()
    };
    Ok(Quest {
        id,
        name: data.name,
        description: data.description,
        end_text: data.end_text,
        turn_in: data.turnin.into_iter().filter_map(item).collect(),
        required,
        rewards: data
            .reward
            .into_iter()
            .map(|reward| {
                let meta = meta(reward.id);
                QuestReward {
                    id: reward.id,
                    name: meta.name.clone(),
                    qty: reward.qty,
                    max_stack: meta.max_stack,
                    temp: meta.temp,
                    description: meta.description.clone(),
                    kind: meta.kind.clone(),
                    member: meta.member,
                    coins: meta.coins,
                    chance: reward.rate,
                    reward_kind: reward.kind,
                }
            })
            .collect(),
        once: data.once,
        slot: data.slot,
        value: data.value,
        period: data
            .field
            .filter(|field| !field.is_empty())
            .map(|field| QuestPeriod {
                field,
                index: data.index,
            }),
        member: data.member,
        level: data.level,
        class: (data.class > 0).then_some(ItemId(data.class)),
        required_cp: data.required_cp,
        faction: (data.faction > 1).then_some(FactionId(data.faction)),
        required_rep: data.required_rep,
        gold: data.gold,
        exp: data.exp,
    })
}

#[derive(Deserialize, Default)]
struct QuestItemData {
    #[serde(rename = "sName", default)]
    name: String,
    #[serde(rename = "iStk", default, deserialize_with = "flex::int")]
    max_stack: u32,
    #[serde(rename = "bTemp", default, deserialize_with = "flex::bool")]
    temp: bool,
    #[serde(rename = "sDesc", default)]
    description: String,
    #[serde(rename = "sType", default)]
    kind: String,
    #[serde(rename = "bUpg", default, deserialize_with = "flex::bool")]
    member: bool,
    #[serde(rename = "bCoins", default, deserialize_with = "flex::bool")]
    coins: bool,
}

fn collect_items(value: &Value, items: &mut HashMap<ItemId, QuestItemData>) {
    let Value::Object(map) = value else { return };
    if let Some(id) = map.get("ItemID") {
        if let (Ok(id), Ok(item)) = (ItemId::deserialize(id), QuestItemData::deserialize(value)) {
            items.insert(id, item);
        }
    } else {
        for (key, nested) in map {
            if let Ok(id) = key.parse::<i64>()
                && nested.is_object()
                && nested.get("ItemID").is_none()
                && let Ok(item) = QuestItemData::deserialize(nested)
            {
                items.insert(ItemId(id), item);
            } else {
                collect_items(nested, items);
            }
        }
    }
}

fn minus_one() -> i64 {
    -1
}

#[derive(Deserialize)]
struct QuestData {
    #[serde(rename = "QuestID", default)]
    id: Option<QuestId>,
    #[serde(rename = "sName", default)]
    name: String,
    #[serde(rename = "sDesc", default)]
    description: String,
    #[serde(rename = "sEndText", default)]
    end_text: String,
    #[serde(default)]
    turnin: Vec<Need>,
    #[serde(default)]
    reqd: Vec<Need>,
    #[serde(rename = "oItems", default)]
    turn_in_items: Value,
    #[serde(rename = "oReqd", default)]
    required_items: Value,
    #[serde(rename = "oRewards", default)]
    reward_items: Value,
    #[serde(default)]
    reward: Vec<RewardData>,
    #[serde(rename = "bOnce", default, deserialize_with = "flex::bool")]
    once: bool,
    #[serde(
        rename = "iSlot",
        default = "minus_one",
        deserialize_with = "flex::int"
    )]
    slot: i64,
    #[serde(rename = "iValue", default, deserialize_with = "flex::int")]
    value: i64,
    #[serde(rename = "sField", default)]
    field: Option<String>,
    #[serde(rename = "iIndex", default, deserialize_with = "flex::int")]
    index: i64,
    #[serde(rename = "bUpg", default, deserialize_with = "flex::bool")]
    member: bool,
    #[serde(rename = "iLvl", default, deserialize_with = "flex::int")]
    level: i64,
    #[serde(rename = "iClass", default, deserialize_with = "flex::int")]
    class: i64,
    #[serde(rename = "iReqCP", default, deserialize_with = "flex::int")]
    required_cp: i64,
    #[serde(rename = "FactionID", default, deserialize_with = "flex::int")]
    faction: i64,
    #[serde(rename = "iReqRep", default, deserialize_with = "flex::int")]
    required_rep: i64,
    #[serde(rename = "iGold", default, deserialize_with = "flex::int")]
    gold: i64,
    #[serde(rename = "iExp", default, deserialize_with = "flex::int")]
    exp: i64,
}

#[derive(Deserialize)]
struct Need {
    #[serde(rename = "ItemID")]
    id: ItemId,
    #[serde(rename = "iQty", default, deserialize_with = "flex::int")]
    qty: i64,
}

#[derive(Deserialize)]
struct RequiredRow {
    #[serde(rename = "ItemID", default)]
    id: Option<ItemId>,
    #[serde(rename = "iQty", default, deserialize_with = "flex::opt_int")]
    qty: Option<i64>,
}

#[derive(Deserialize)]
struct RewardData {
    #[serde(rename = "ItemID")]
    id: ItemId,
    #[serde(rename = "iQty", default, deserialize_with = "flex::int")]
    qty: u32,
    #[serde(rename = "iRate", default, deserialize_with = "flex::float")]
    rate: f64,
    #[serde(rename = "iType", default)]
    kind: RewardKind,
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn quest_progress_pads_short_strings_creates_pages_and_reads_all_achievement_fields() {
        let data = json!({
            "strQuests": "01",
            "ia0": "4",
            "id10": 8,
            "ip12": "2",
            "intLevel": 100
        });
        let mut progress = QuestProgress::from_user_data(data.as_object().unwrap());
        assert_eq!(progress.slot_value(1), 1);
        assert_eq!(progress.slot_value(5), 0);
        assert_eq!(progress.slot_value(205), -1);
        assert_eq!(progress.achievement("ia0", 2), Some(true));
        assert_eq!(progress.achievement("id10", 3), Some(true));
        assert_eq!(progress.achievement("ip12", 1), Some(true));
        assert_eq!(progress.achievement("intLevel", 0), None);

        let update: QuestUpdate =
            serde_json::from_value(json!({"iIndex": 5, "iValue": 12})).unwrap();
        progress.update(&update);
        assert_eq!(progress.slot_value(5), 12);
        assert_eq!(progress.slot_value(3), 0);

        let page_update: QuestUpdate =
            serde_json::from_value(json!({"iIndex": 205, "iValue": 3})).unwrap();
        progress.update(&page_update);
        assert_eq!(progress.slot_value(205), 3);
        assert_eq!(progress.slot_value(200), 0);
    }

    #[test]
    fn quest_parse_tolerates_unknown_reward_types_and_checks_status() {
        let mut quests = Arc::new(BTreeMap::new());
        let list: QuestList = serde_json::from_value(json!({
            "quests": {
                "100": {
                    "QuestID": 100,
                    "sName": "Daily",
                    "iSlot": 5,
                    "iValue": 2,
                    "sField": "id10",
                    "iIndex": 1,
                    "turnin": [
                        {"ItemID": 1, "iQty": 0},
                        {"ItemID": 2, "iQty": 3}
                    ],
                    "reqd": [
                        {"ItemID": 9, "iQty": -1}
                    ],
                    "reward": [
                        {"ItemID": 3, "iQty": 1, "iType": null},
                        {"ItemID": 4, "iQty": 1, "iType": 9}
                    ],
                    "oItems": {
                        "2": {"ItemID": 2, "sName": "Token", "iStk": 10}
                    }
                }
            }
        }))
        .unwrap();
        assert!(learn(&mut quests, list).is_empty());
        let quest = &quests[&QuestId(100)];
        assert_eq!(quest.turn_in.len(), 1);
        assert_eq!(quest.turn_in[0].id, ItemId(2));
        assert!(quest.required.is_empty());
        assert_eq!(quest.rewards[0].reward_kind, RewardKind::Always);
        assert_eq!(quest.rewards[1].reward_kind, RewardKind::Other(9));

        let mut me = Me {
            level: 50,
            ..Me::default()
        };
        let data = json!({"strQuests": "00", "id10": 0});
        me.quests = QuestProgress::from_user_data(data.as_object().unwrap());
        let held = Held {
            items: &[],
            temp: &[],
        };
        assert_eq!(status(quest, &me, held, &[]), QuestStatus::Locked);
        assert!(matches!(
            turn_in_limit(quest, held),
            Err(TurnInError::MissingItem {
                id: ItemId(2),
                need: 3,
                have: 0,
                ..
            })
        ));

        let advance: QuestUpdate =
            serde_json::from_value(json!({"iIndex": 5, "iValue": 1})).unwrap();
        me.quests.update(&advance);
        assert_eq!(status(quest, &me, held, &[]), QuestStatus::Available);

        let done: AchievementUpdate =
            serde_json::from_value(json!({"field": "id10", "index": 1, "value": 1})).unwrap();
        me.quests.set_achievement(&done);
        assert_eq!(status(quest, &me, held, &[]), QuestStatus::DoneThisPeriod);
    }

    #[test]
    fn quest_falls_back_to_o_reqd_when_reqd_is_absent() {
        let mut quests = Arc::new(BTreeMap::new());
        let list: QuestList = serde_json::from_value(json!({
            "quests": {
                "200": {
                    "QuestID": 200,
                    "sName": "Gated",
                    "oReqd": {
                        "7": {"ItemID": 7, "sName": "Key", "iQty": 2}
                    }
                }
            }
        }))
        .unwrap();
        assert!(learn(&mut quests, list).is_empty());
        let quest = &quests[&QuestId(200)];
        assert_eq!(quest.required.len(), 1);
        assert_eq!(quest.required[0].id, ItemId(7));
        assert_eq!(quest.required[0].qty, 2);
        assert_eq!(quest.required[0].name, "Key");

        let me = Me::default();
        let empty = Held {
            items: &[],
            temp: &[],
        };
        assert_eq!(status(quest, &me, empty, &[]), QuestStatus::Locked);

        let key: Item = serde_json::from_value(json!({
            "ItemID": 7, "CharItemID": 70, "sName": "Key", "iQty": 2
        }))
        .unwrap();
        let held = Held {
            items: &[key],
            temp: &[],
        };
        assert_eq!(status(quest, &me, held, &[]), QuestStatus::Available);
    }
}
