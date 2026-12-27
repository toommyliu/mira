use std::collections::{BTreeMap, BTreeSet, HashMap};

use serde_json::Value;

use super::{CharItemId, ItemId, char_id, flag, int, item_id};
use crate::{EquipmentSlot, diagnostic::RowErrors, state::RANK_THRESHOLDS};

pub use crate::model::inventory::ItemPool as Pool;

impl Pool {
    pub const MISC_TYPES: [&'static str; 4] = ["Item", "Note", "Quest Item", "Resource"];

    pub fn of(row: &Value) -> Self {
        match row["sType"].as_str().unwrap_or_default() {
            "Class" => Self::Class,
            "House" | "Floor Item" | "Wall Item" | "Guild" => Self::House,
            _ if flag(row, "bHouse") => Self::House,
            "Item" if numeric_meta(&row["sMeta"]) => Self::Bag,
            kind if Self::MISC_TYPES.contains(&kind) => Self::Misc,
            _ => Self::Bag,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Bag => "bag",
            Self::Misc => "misc",
            Self::Class => "class",
            Self::House => "house",
        }
    }
}

fn numeric_meta(meta: &Value) -> bool {
    let text = meta.as_str().unwrap_or_default().trim();
    meta.as_u64().is_some() || !text.is_empty() && text.bytes().all(|c| c.is_ascii_digit())
}

#[derive(Debug)]
pub struct Stack {
    pub id: ItemId,
    pub char_id: Option<CharItemId>,
    pub qty: i64,
    pub pool: Pool,
    pub(super) wire: Value,
}

impl Stack {
    pub fn slot(&self) -> EquipmentSlot<'_> {
        EquipmentSlot(self.text("sES"))
    }

    pub fn usable(&self) -> bool {
        self.text("sType").eq_ignore_ascii_case("Item")
    }

    pub fn server_use(&self) -> bool {
        let link = self.text("sLink");
        self.text("sType").eq_ignore_ascii_case("ServerUse")
            || link.eq_ignore_ascii_case("elixir")
            || link.eq_ignore_ascii_case("tonic")
    }

    pub(super) fn new(id: ItemId, mut wire: Value) -> Self {
        if item_id(&wire) != Some(id) {
            wire["ItemID"] = id.0.into();
        }
        let pool = Pool::of(&wire);
        let qty = int(&wire, "iQty").unwrap_or_else(|| i64::from(pool != Pool::Class));
        if wire["iQty"].is_null() {
            wire["iQty"] = qty.into();
        }
        Self {
            id,
            char_id: char_id(&wire),
            qty: qty.max(0),
            pool,
            wire,
        }
    }

    // A later award can omit fields already sent for this item. Ownership and
    // enhancements belong to the old character stack and must not carry over.
    pub(super) fn template(id: ItemId, mut wire: Value) -> Self {
        if let Some(fields) = wire.as_object_mut() {
            for key in [
                "CharItemID",
                "bEquip",
                "bBank",
                "EnhID",
                "EnhLvl",
                "EnhPatternID",
                "ProcID",
                "EnhDPS",
                "EnhRng",
                "EnhRty",
                "iEnh",
                "iQty",
                "iQtyNow",
            ] {
                fields.remove(key);
            }
            if let Some(worn) = fields.get_mut("bWear") {
                *worn = 0.into();
            }
        }
        Self::new(id, wire)
    }

    pub fn wire(&self) -> &Value {
        &self.wire
    }

    pub fn text(&self, key: &str) -> &str {
        self.wire[key].as_str().unwrap_or_default()
    }

    pub fn number(&self, key: &str) -> Option<i64> {
        int(&self.wire, key)
    }

    pub fn flag(&self, key: &str) -> bool {
        flag(&self.wire, key)
    }

    pub fn name(&self) -> &str {
        self.text("sName")
    }

    pub fn quantity(&self) -> i64 {
        if self.pool == Pool::Class {
            1
        } else {
            self.qty
        }
    }

    pub fn class_rank(&self) -> Option<i64> {
        (self.pool == Pool::Class)
            .then(|| 1 + RANK_THRESHOLDS.partition_point(|&floor| self.qty >= floor) as i64)
    }

    pub(super) fn set_qty(&mut self, qty: i64) {
        self.qty = qty.max(0);
        self.wire["iQty"] = self.qty.into();
    }

    pub(super) fn patch(&mut self, row: &Value) {
        if let Some(fields) = row.as_object() {
            for (key, value) in fields {
                if matches!(
                    key.as_str(),
                    "cmd" | "bSuccess" | "bitSuccess" | "iQty" | "iQtyNow" | "ItemID"
                ) || value.is_null()
                    || self.wire.get(key) == Some(value)
                    || (key == "sName" && !value.is_string())
                    || (key == "CharItemID" && char_id(row).is_none())
                {
                    continue;
                }
                self.wire[key] = value.clone();
            }
        }
        self.char_id = char_id(&self.wire);
        self.pool = Pool::of(&self.wire);
    }
}

// A stack keeps its position when another stack is removed. The indexes
// return matches in the order the game uses for first-match lookups.
#[derive(Debug, Default)]
pub struct Stacks {
    pub(super) rows: BTreeMap<usize, Stack>,
    ids: HashMap<ItemId, Vec<usize>>,
    names: HashMap<String, Vec<usize>>,
    chars: HashMap<CharItemId, usize>,
    equipped: BTreeSet<usize>,
    counts: [usize; 4],
}

impl Stacks {
    pub fn iter(&self) -> impl Iterator<Item = &Stack> {
        self.rows.values()
    }

    pub fn equipped(&self) -> impl Iterator<Item = &Stack> {
        self.equipped.iter().map(|pos| &self.rows[pos])
    }

    pub(super) fn class_mut(&mut self, name: Option<&str>) -> Option<&mut Stack> {
        let is_class = |pos: &&usize| self.rows[*pos].pool == Pool::Class;
        let pos = match name {
            Some(name) => self
                .names
                .get(&name.trim().to_lowercase())?
                .iter()
                .find(is_class),
            None => self.equipped.iter().find(is_class),
        }?;
        self.rows.get_mut(pos)
    }

    pub(super) fn unequip_where(&mut self, matches: impl Fn(&Stack) -> bool) {
        self.equipped.retain(|pos| {
            let item = self.rows.get_mut(pos).unwrap();
            if matches(item) {
                item.wire["bEquip"] = 0.into();
                return false;
            }
            true
        });
    }

    pub(super) fn set_equipped(&mut self, pos: usize, on: bool) {
        self.rows.get_mut(&pos).unwrap().wire["bEquip"] = i64::from(on).into();
        if on {
            self.equipped.insert(pos);
        } else {
            self.equipped.remove(&pos);
        }
    }

    pub fn len(&self) -> usize {
        self.rows.len()
    }

    pub fn is_empty(&self) -> bool {
        self.rows.is_empty()
    }

    pub fn count(&self, pool: Pool) -> usize {
        self.counts[pool as usize]
    }

    pub fn by_id(&self, id: ItemId) -> impl DoubleEndedIterator<Item = &Stack> {
        self.ids
            .get(&id)
            .into_iter()
            .flatten()
            .map(|pos| &self.rows[pos])
    }

    pub(super) fn enhance(&mut self, id: ItemId, body: &Value) {
        let Some(positions) = self.ids.get(&id) else {
            return;
        };
        for pos in positions {
            let item = &mut self.rows.get_mut(pos).unwrap().wire;
            for (key, field) in [
                ("EnhID", "EnhID"),
                ("EnhID", "iEnh"),
                ("EnhPID", "EnhPatternID"),
                ("EnhPatternID", "EnhPatternID"),
                ("EnhLvl", "EnhLvl"),
                ("ProcID", "ProcID"),
                ("EnhDPS", "EnhDPS"),
                ("EnhRng", "EnhRng"),
                ("EnhRty", "EnhRty"),
            ] {
                if let Some(value) = body.get(key) {
                    item[field] = value.clone();
                } else if body.get("EnhID").is_some()
                    && matches!(field, "ProcID" | "EnhDPS" | "EnhRng" | "EnhRty")
                    && let Some(fields) = item.as_object_mut()
                {
                    fields.remove(field);
                }
            }
        }
    }

    pub fn by_char_id(&self, id: CharItemId) -> Option<&Stack> {
        self.chars.get(&id).map(|pos| &self.rows[pos])
    }

    pub fn by_name<'a>(&'a self, name: &str) -> impl Iterator<Item = &'a Stack> + use<'a> {
        let trimmed = name.trim();
        let exact = (trimmed != name).then(|| name.to_lowercase());
        self.by_trimmed_name(trimmed).filter(move |item| {
            exact
                .as_ref()
                .is_none_or(|name| item.name().to_lowercase() == *name)
        })
    }

    /// Skua trims the stored label only. A padded query cannot match it.
    pub fn by_trimmed_name<'a>(&'a self, name: &str) -> impl Iterator<Item = &'a Stack> + use<'a> {
        self.names
            .get(&name.to_lowercase())
            .into_iter()
            .flatten()
            .map(|pos| &self.rows[pos])
    }

    pub fn matching_ids<'a>(&'a self, ids: &[ItemId]) -> impl Iterator<Item = &'a Stack> + use<'a> {
        let mut positions: Vec<_> = ids
            .iter()
            .filter_map(|id| self.ids.get(id))
            .flatten()
            .copied()
            .collect();
        positions.sort_unstable();
        positions.dedup();
        positions.into_iter().map(|pos| &self.rows[&pos])
    }

    pub fn containing_name(&self, fragment: &str) -> Vec<&Stack> {
        let needle = fragment.to_lowercase();
        if needle.trim() != needle {
            return self
                .iter()
                .filter(|item| item.name().to_lowercase().contains(&needle))
                .collect();
        }
        let mut positions: Vec<_> = self
            .names
            .iter()
            .filter(|(name, _)| name.contains(&needle))
            .flat_map(|(_, keys)| keys)
            .collect();
        positions.sort_unstable();
        positions.into_iter().map(|pos| &self.rows[pos]).collect()
    }

    pub(super) fn from_rows(errors: &mut RowErrors, rows: &[Value]) -> Self {
        let mut stacks = Self::default();
        for (index, row) in rows.iter().enumerate() {
            if let Some(id) = item_id(row) {
                stacks.push(Stack::new(id, row.clone()));
            } else {
                errors.record(format_args!("invalid ItemID at row {index}"), row);
            }
        }
        stacks
    }

    pub(super) fn position(&self, id: ItemId, char_id: Option<CharItemId>) -> Option<usize> {
        let matches = self.ids.get(&id)?;
        match char_id {
            Some(key) => self
                .chars
                .get(&key)
                .copied()
                .filter(|pos| self.rows[pos].id == id),
            None => matches.first().copied(),
        }
    }

    pub(super) fn update_position(
        &self,
        id: ItemId,
        character: Option<CharItemId>,
    ) -> Option<usize> {
        self.position(id, character).or_else(|| {
            self.ids
                .get(&id)?
                .iter()
                .copied()
                .find(|pos| self.rows[pos].char_id.is_none())
        })
    }

    pub(super) fn push(&mut self, item: Stack) -> usize {
        let pos = self.rows.last_key_value().map_or(0, |(last, _)| last + 1);
        self.ids.entry(item.id).or_default().push(pos);
        self.names
            .entry(item.name().trim().to_lowercase())
            .or_default()
            .push(pos);
        if let Some(id) = item.char_id {
            self.chars.insert(id, pos);
        }
        if item.flag("bEquip") {
            self.equipped.insert(pos);
        }
        self.counts[item.pool as usize] += 1;
        self.rows.insert(pos, item);
        pos
    }

    pub(super) fn patch(&mut self, pos: usize, row: &Value, qty: i64) {
        let item = self.rows.get_mut(&pos).unwrap();
        let character = item.char_id;
        let rename = row["sName"]
            .as_str()
            .is_some_and(|name| name != item.name());
        if rename {
            remove_key(&mut self.names, item.name().trim().to_lowercase(), pos);
        }
        self.counts[item.pool as usize] -= 1;
        item.patch(row);
        item.set_qty(qty);
        self.counts[item.pool as usize] += 1;
        if rename {
            let keys = self
                .names
                .entry(item.name().trim().to_lowercase())
                .or_default();
            keys.insert(keys.partition_point(|key| *key < pos), pos);
        }
        if character != item.char_id {
            if let Some(id) = character {
                self.chars.remove(&id);
            }
            if let Some(id) = item.char_id {
                self.chars.insert(id, pos);
            }
        }
        if row.get("bEquip").is_some() {
            if item.flag("bEquip") {
                self.equipped.insert(pos);
            } else {
                self.equipped.remove(&pos);
            }
        }
    }

    pub(super) fn take(&mut self, pos: usize) -> Stack {
        let item = self.rows.remove(&pos).unwrap();
        remove_key(&mut self.ids, item.id, pos);
        remove_key(&mut self.names, item.name().trim().to_lowercase(), pos);
        if let Some(id) = item.char_id
            && self.chars.get(&id) == Some(&pos)
        {
            self.chars.remove(&id);
        }
        self.equipped.remove(&pos);
        self.counts[item.pool as usize] -= 1;
        item
    }
}

fn remove_key<K: std::hash::Hash + Eq>(index: &mut HashMap<K, Vec<usize>>, key: K, pos: usize) {
    let keys = index.get_mut(&key).unwrap();
    keys.retain(|key| *key != pos);
    if keys.is_empty() {
        index.remove(&key);
    }
}
