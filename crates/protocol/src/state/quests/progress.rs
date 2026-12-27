use super::int;
use crate::{FactionId, flex, state::RANK_THRESHOLDS};
use serde_json::Value;
use std::collections::BTreeMap;

#[derive(Debug, Default)]
pub(super) struct Progress {
    pub activated: bool,
    pub access_level: Option<i64>,
    pub factions: Vec<Value>,
    faction_index: BTreeMap<FactionId, usize>,
    slots: BTreeMap<i64, Vec<u8>>,
    flags: BTreeMap<String, i64>,
}

impl Progress {
    pub fn load(&mut self, data: &Value) {
        let Some(fields) = data.as_object() else {
            return;
        };
        if let Some(flag) = int(&data["intActivationFlag"]) {
            self.activated = flag >= 5;
        }
        self.access_level = int(&data["intAccessLevel"]).or(self.access_level);
        for (key, value) in fields {
            if let Some(suffix) = key.strip_prefix("strQuests") {
                let page = match suffix {
                    "" => 0,
                    n => match n.parse::<i64>() {
                        Ok(n) if n > 1 => n - 1,
                        _ => continue,
                    },
                };
                if let Some(s) = value.as_str() {
                    self.slots.insert(page, s.bytes().take(100).collect());
                }
            } else if matches!(
                key.as_bytes(),
                [b'i', b'a' | b'q' | b'd' | b'w' | b'm' | b'p', b'0'..=b'9']
            ) && let Some(bits) = int(value)
            {
                self.flags.insert(key.clone(), bits);
            }
        }
    }

    pub fn value(&self, slot: i64) -> Option<i64> {
        // getQuestValue returns -1 for an absent page. A missing digit on
        // an existing page is NaN and fails both comparison directions.
        let Some(page) = self.slots.get(&(slot / 100)) else {
            return Some(-1);
        };
        let digit = *page.get((slot % 100) as usize)?;
        char::from(digit).to_digit(36).map(i64::from)
    }

    pub fn update(&mut self, slot: i64, value: i64) {
        let Some(page) = self.slots.get_mut(&(slot / 100)).filter(|_| slot >= 0) else {
            return;
        };
        let digit = match value {
            0..=9 => b'0' + value as u8,
            10..=35 => b'A' + (value - 10) as u8,
            _ => b'0',
        };
        if let Some(stored) = page.get_mut((slot % 100) as usize) {
            *stored = digit;
        } else {
            page.push(digit);
        }
    }

    pub fn achievement(&self, field: &str, bit: i64) -> Option<bool> {
        if !(0..32).contains(&bit) {
            return None;
        }
        Some(self.flags.get(field)? & (1 << bit) != 0)
    }

    pub fn set_achievement(&mut self, body: &Value) {
        if let (Some(field), Some(bit), Ok(value)) = (
            body["field"].as_str(),
            int(&body["index"]),
            flex::bool(&body["value"]),
        ) && (0..32).contains(&bit)
        {
            self.set_flag(field, bit, value);
        }
    }

    pub fn set_flag(&mut self, field: &str, bit: i64, value: bool) {
        let bits = self.flags.entry(field.to_owned()).or_default();
        if value {
            *bits |= 1 << bit;
        } else {
            *bits &= !(1 << bit);
        }
    }

    pub fn load_factions(&mut self, factions: &Value) {
        self.factions.clear();
        self.faction_index.clear();
        if let Some(rows) = factions.as_array() {
            self.factions.reserve(rows.len());
            for row in rows {
                self.add_faction(row);
            }
        }
    }

    pub fn add_faction(&mut self, row: &Value) {
        let Some(id) = int(&row["FactionID"]).filter(|&id| id > 0).map(FactionId) else {
            return;
        };
        let mut faction = row.clone();
        set_rep(&mut faction, int(&row["iRep"]).unwrap_or(0));
        if let Some(&index) = self.faction_index.get(&id) {
            self.factions[index] = faction;
        } else {
            self.faction_index.insert(id, self.factions.len());
            self.factions.push(faction);
        }
    }

    pub fn gain_rep(&mut self, id: FactionId, amount: i64) {
        if let Some(&index) = self.faction_index.get(&id) {
            let row = &mut self.factions[index];
            let rep = row["iRep"].as_i64().unwrap_or(0).saturating_add(amount);
            set_rep(row, rep);
        }
    }

    pub fn faction(&self, id: FactionId) -> Option<&Value> {
        self.factions.get(*self.faction_index.get(&id)?)
    }

    pub fn reputation(&self, id: FactionId) -> i64 {
        self.faction(id)
            .and_then(|row| row["iRep"].as_i64())
            .unwrap_or(0)
    }
}

fn set_rep(row: &mut Value, rep: i64) {
    let reached = RANK_THRESHOLDS.partition_point(|&points| rep >= points);
    let floor = reached.checked_sub(1).map_or(0, |i| RANK_THRESHOLDS[i]);
    let next = RANK_THRESHOLDS
        .get(reached)
        .map_or(0, |points| points - floor);
    row["iRep"] = rep.into();
    row["iRank"] = (reached + 1).into();
    row["iSpillRep"] = (rep - floor).into();
    row["iRepToRank"] = next.into();
}
