use super::{Cadence, RewardKind, flag, int, rows};
use crate::model::{inventory::ItemCount, quests::QuestReward};
use crate::{FactionId, ItemId, QuestId, flex};
use serde_json::Value;

#[derive(Debug)]
pub struct QuestDefinition {
    pub wire: Value,
    pub id: QuestId,
    pub name: String,
    pub once: bool,
    pub record: Option<(i64, i64)>,
    pub requirements: Vec<ItemCount>,
    pub rewards: Vec<QuestReward>,
    pub(super) period: Option<(String, i64)>,
    pub(super) required: Vec<ItemCount>,
    pub(super) level: i64,
    pub(super) member: bool,
    pub(super) email: bool,
    pub(super) class: Option<(ItemId, i64)>,
    pub(super) faction: Option<(FactionId, i64)>,
    pub(super) dynamic: bool,
}

impl QuestDefinition {
    pub const IN_PROGRESS: &str = "p";
    pub const READY_TO_TURN_IN: &str = "c";

    pub(super) fn parse(id: QuestId, data: &Value) -> Option<Self> {
        if !data.is_object()
            || id.0 <= 0
            || (data.get("QuestID").is_some() && int(&data["QuestID"]) != Some(id.0))
        {
            return None;
        }
        let slot = int(&data["iSlot"]).unwrap_or(-1);
        let value = int(&data["iValue"]).unwrap_or(0);
        let period = data["sField"]
            .as_str()
            .map(|field| (field.to_owned(), int(&data["iIndex"]).unwrap_or(0)));
        let class = int(&data["iClass"])
            .filter(|&class| class > 0)
            .map(|class| (ItemId(class), int(&data["iReqCP"]).unwrap_or(0)));
        let faction = int(&data["FactionID"])
            .filter(|&id| id > 1)
            .map(|id| (FactionId(id), int(&data["iReqRep"]).unwrap_or(0)));
        Some(Self {
            id,
            wire: data.clone(),
            name: data["sName"].as_str().unwrap_or_default().to_owned(),
            once: flag(&data["bOnce"]),
            record: (slot >= 0 && value >= 1).then_some((slot, value)),
            requirements: requirements(&data["turnin"], &data["oItems"])?,
            rewards: rewards(data)?,
            period,
            required: requirements(&data["reqd"], &data["oReqd"])?,
            level: int(&data["iLvl"]).unwrap_or(0),
            member: flag(&data["bUpg"]),
            email: data["sMeta"]
                .as_str()
                .is_some_and(|s| s.contains("EmailConfirm")),
            class,
            faction,
            dynamic: !data["strDynamic"].is_null(),
        })
    }

    pub fn cadence(&self) -> Cadence {
        match self.period.as_ref().map(|(field, _)| field.as_str()) {
            None => Cadence::None,
            Some("im0") => Cadence::Monthly,
            Some("iw0") => Cadence::Weekly,
            Some(_) => Cadence::Daily,
        }
    }

    pub fn needs_choice(&self) -> bool {
        self.rewards.iter().any(|r| r.kind == RewardKind::Choice)
    }

    pub fn offers(&self, id: ItemId) -> bool {
        self.rewards
            .iter()
            .any(|r| r.kind == RewardKind::Choice && r.item.id() == id)
    }
}

pub(super) fn requirements(list: &Value, items: &Value) -> Option<Vec<ItemCount>> {
    if !list.is_null() && !list.is_array() && !list.is_object() {
        return None;
    }
    rows(list)
        .map(|need| {
            let id = int(&need["ItemID"]).filter(|&id| id > 0)?;
            let quantity = int(&need["iQty"]).filter(|&qty| qty > 0)?;
            let name = need["sName"]
                .as_str()
                .or_else(|| items[id.to_string()]["sName"].as_str());
            Some(ItemCount {
                item_id: id.try_into().ok()?,
                name: name.unwrap_or_default().to_owned(),
                quantity: quantity.try_into().ok()?,
            })
        })
        .collect()
}

fn rewards(data: &Value) -> Option<Vec<QuestReward>> {
    use RewardKind::*;
    let mut rates: Vec<_> = rows(&data["reward"]).collect();
    let mut result = Vec::with_capacity(rates.len());
    for (group, kind) in [
        ("itemsS", Guaranteed),
        ("itemsC", Choice),
        ("itemsR", Roll),
        ("itemsrand", Random),
    ] {
        for item in rows(&data["oRewards"][group]) {
            let id = int(&item["ItemID"]).filter(|&id| id > 0)?;
            let qty = int(&item["iQty"]);
            // The same item can be offered at more than one quantity and rate.
            let rate = rates
                .iter()
                .position(|rate| {
                    int(&rate["ItemID"]) == Some(id)
                        && qty.is_none_or(|n| int(&rate["iQty"]) == Some(n))
                })
                .map_or(&Value::Null, |at| rates.remove(at));
            result.push(reward(item, rate, kind)?);
        }
    }
    // A response can carry the flat reward table without metadata for
    // every item. A missing choice row must not turn a choice into -1.
    if !rates.is_empty() {
        let grouped = !result.is_empty();
        for rate in rates {
            let kind = match rate.get("iType") {
                None if grouped => continue,
                None => Guaranteed,
                Some(value) => match int(value)? {
                    0 => Guaranteed,
                    1 => Roll,
                    2 => Choice,
                    3 => Random,
                    _ => return None,
                },
            };
            result.push(reward(rate, rate, kind)?);
        }
        result.sort_by_key(|reward| reward.kind);
    }
    let random_count = result.iter().filter(|r| r.kind == Random).count();
    for reward in result.iter_mut().filter(|r| r.kind == Random) {
        reward.drop_chance = 100.0 / random_count as f64;
    }
    Some(result)
}

fn reward(item: &Value, rate: &Value, kind: RewardKind) -> Option<QuestReward> {
    Some(QuestReward {
        item: ItemCount {
            item_id: flex::int::<_, i32>(&item["ItemID"])
                .ok()
                .filter(|&id| id > 0)?,
            name: item["sName"].as_str().unwrap_or_default().to_owned(),
            quantity: int(&item["iQty"])
                .or_else(|| int(&rate["iQty"]))
                .unwrap_or(1)
                .try_into()
                .ok()?,
        },
        max_stack: int(&item["iStk"]).unwrap_or(1).try_into().ok()?,
        kind,
        drop_chance: flex::float(&rate["iRate"]).unwrap_or(100.0),
    })
}
