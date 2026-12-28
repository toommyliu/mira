use std::borrow::Cow;

use serde::{Deserialize, Deserializer, de::IgnoredAny};

use super::{Format, Packet};
use crate::{
    MonMapId, fields,
    model::{combat::Vitals, world::Drop},
};

pub const DUNGEON_MOVE: &str = "dungeonMTC";

pub fn dungeon_move(body: &serde_json::Value) -> Option<(&str, &str)> {
    if body[2] != "true" {
        return None;
    }
    let (cell, pad) = body[3].as_str()?.split_once(',')?;
    (!cell.is_empty() && !pad.is_empty()).then_some((cell, pad))
}

#[derive(Deserialize)]
pub struct WarningLine {
    _cmd: IgnoredAny,
    _room: IgnoredAny,
    pub message: String,
}

impl Packet for WarningLine {
    const FORMAT: Format = Format::Str;
    const CMD: &'static str = "warning";
}

#[derive(Deserialize)]
#[serde(from = "Vec<serde_json::Value>")]
pub struct LoginResponse {
    pub success: bool,
    pub server_time: Option<String>,
}

impl Packet for LoginResponse {
    const FORMAT: Format = Format::Str;
    const CMD: &'static str = "loginResponse";
}

impl From<Vec<serde_json::Value>> for LoginResponse {
    fn from(fields: Vec<serde_json::Value>) -> Self {
        let field = |index: usize| fields.get(index).and_then(serde_json::Value::as_str);
        Self {
            success: matches!(field(2), Some("1" | "true" | "True")),
            server_time: field(6).map(str::to_owned),
        }
    }
}

pub(crate) fn map_name(area: &str) -> &str {
    area.rsplit_once('-')
        .filter(|(_, room)| room.parse::<u32>().is_ok())
        .map_or(area, |(map, _)| map)
}

pub struct MoveToAreaPacket {
    pub map: String,
}

impl<'de> Deserialize<'de> for MoveToAreaPacket {
    fn deserialize<D: Deserializer<'de>>(input: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(untagged)]
        enum Name<'a> {
            Text(#[serde(borrow)] Cow<'a, str>),
            Invalid(IgnoredAny),
        }

        #[derive(Deserialize)]
        struct Names<'a> {
            #[serde(rename = "strMapName", borrow)]
            map: Option<Name<'a>>,
            #[serde(rename = "areaName", borrow)]
            area: Option<Name<'a>>,
        }

        let names = Names::deserialize(input)?;
        let map = match (names.map, names.area) {
            (Some(Name::Text(map)), _) => map.into_owned(),
            (_, Some(Name::Text(area))) => {
                let mut map = area.into_owned();
                map.truncate(map_name(&map).len());
                map
            }
            _ => String::new(),
        };
        Ok(Self { map })
    }
}

impl Packet for MoveToAreaPacket {
    const FORMAT: Format = Format::Json;
    const CMD: &'static str = "moveToArea";
}

#[derive(Deserialize)]
pub struct GoldExpPacket {}

impl Packet for GoldExpPacket {
    const FORMAT: Format = Format::Json;
    const CMD: &'static str = "addGoldExp";
}

#[derive(Deserialize)]
pub struct ServerLine {
    _cmd: IgnoredAny,
    _room: IgnoredAny,
    pub message: String,
}

impl Packet for ServerLine {
    const FORMAT: Format = Format::Str;
    const CMD: &'static str = "server";
}

#[derive(Deserialize)]
pub struct WearLoadoutPacket {
    pub uid: i64,
    #[serde(default)]
    pub success: bool,
}

impl Packet for WearLoadoutPacket {
    const FORMAT: Format = Format::Json;
    const CMD: &'static str = "wearLoadout";
}

pub struct PlayerUpdate {
    pub username: String,
    pub afk: Option<bool>,
    pub cell: Option<String>,
    pub pad: Option<String>,
    pub vitals: Vitals,
    pub joined: bool,
}

#[derive(Deserialize)]
pub struct PlayerUpdatePacket {
    #[serde(rename = "unm", deserialize_with = "fields::text")]
    username: String,
    #[serde(rename = "o", default)]
    changes: Changes,
}

#[derive(Default, Deserialize)]
struct Changes {
    #[serde(default, deserialize_with = "flagged")]
    afk: Option<bool>,
    #[serde(rename = "strFrame")]
    cell: Option<String>,
    #[serde(rename = "strPad")]
    pad: Option<String>,
    #[serde(rename = "intState", default, deserialize_with = "fields::integer")]
    state: Option<i32>,
    #[serde(rename = "intHP", default, deserialize_with = "fields::integer")]
    hp: Option<i32>,
    #[serde(rename = "intMP", default, deserialize_with = "fields::integer")]
    mp: Option<i32>,
    #[serde(rename = "strUsername")]
    everything: Option<IgnoredAny>,
}

fn flagged<'de, D: Deserializer<'de>>(input: D) -> Result<Option<bool>, D::Error> {
    fields::flag(input).map(Some)
}

impl Packet for PlayerUpdatePacket {
    const FORMAT: Format = Format::Json;
    const CMD: &'static str = "uotls";
}

impl Changes {
    fn update(&self, username: &str) -> PlayerUpdate {
        PlayerUpdate {
            username: username.to_owned(),
            afk: self.afk,
            cell: self.cell.clone(),
            pad: self.pad.clone(),
            vitals: Vitals {
                state: self.state,
                hp: self.hp,
                mp: self.mp,
                ..Vitals::default()
            },
            joined: self.everything.is_some(),
        }
    }
}

impl From<&PlayerUpdatePacket> for PlayerUpdate {
    fn from(packet: &PlayerUpdatePacket) -> Self {
        packet.changes.update(&packet.username)
    }
}

#[derive(Deserialize)]
pub struct PlayerUpdateLine {
    _cmd: IgnoredAny,
    _room: IgnoredAny,
    username: String,
    #[serde(deserialize_with = "line_changes")]
    changes: Changes,
}

fn line_changes<'de, D: Deserializer<'de>>(input: D) -> Result<Changes, D::Error> {
    let mut changes = Changes::default();
    for field in String::deserialize(input)?.split(',') {
        let Some((key, value)) = field.split_once(':') else {
            continue;
        };
        let value = value.trim();
        match key {
            "afk" => changes.afk = Some(value == "true"),
            "strFrame" => changes.cell = Some(value.to_owned()),
            "strPad" => changes.pad = Some(value.to_owned()),
            "intState" => changes.state = value.parse().ok(),
            "intHP" => changes.hp = value.parse().ok(),
            "intMP" => changes.mp = value.parse().ok(),
            _ => {}
        }
    }
    Ok(changes)
}

impl Packet for PlayerUpdateLine {
    const FORMAT: Format = Format::Str;
    const CMD: &'static str = "uotls";
}

impl From<&PlayerUpdateLine> for PlayerUpdate {
    fn from(line: &PlayerUpdateLine) -> Self {
        line.changes.update(&line.username)
    }
}

#[derive(Deserialize)]
pub struct ExitAreaLine {
    _cmd: IgnoredAny,
    _room: IgnoredAny,
    _id: IgnoredAny,
    #[serde(deserialize_with = "fields::text")]
    pub username: String,
}

impl Packet for ExitAreaLine {
    const FORMAT: Format = Format::Str;
    const CMD: &'static str = "exitArea";
}

#[derive(Deserialize)]
pub struct EventPacket {
    pub args: EventArgs,
}

#[derive(Deserialize)]
pub struct EventArgs {
    #[serde(rename = "zoneSet", default)]
    pub zone_set: String,
}

impl Packet for EventPacket {
    const FORMAT: Format = Format::Json;
    const CMD: &'static str = "event";
}

#[derive(Deserialize)]
pub struct RespawnMonLine {
    _cmd: serde::de::IgnoredAny,
    _room: serde::de::IgnoredAny,
    #[serde(deserialize_with = "id_list")]
    pub ids: Vec<MonMapId>,
}

impl Packet for RespawnMonLine {
    const FORMAT: Format = Format::Str;
    const CMD: &'static str = "respawnMon";
}

#[derive(Deserialize)]
pub struct MonsterStateLine {
    _cmd: serde::de::IgnoredAny,
    _room: serde::de::IgnoredAny,
    #[serde(deserialize_with = "packet_mon_map_id")]
    pub id: Option<MonMapId>,
    _state: serde::de::IgnoredAny,
}

impl Packet for MonsterStateLine {
    const FORMAT: Format = Format::Str;
    const CMD: &'static str = "mtls";
}

#[derive(Deserialize)]
pub struct MonsterStatePacket {
    #[serde(default, deserialize_with = "packet_mon_map_id")]
    pub id: Option<MonMapId>,
}

impl Packet for MonsterStatePacket {
    const FORMAT: Format = Format::Json;
    const CMD: &'static str = "mtls";
}

fn packet_mon_map_id<'de, D: Deserializer<'de>>(input: D) -> Result<Option<MonMapId>, D::Error> {
    Ok(fields::integer(input)?.map(MonMapId))
}

fn id_list<'de, D: Deserializer<'de>>(input: D) -> Result<Vec<MonMapId>, D::Error> {
    let ids = match serde_json::Value::deserialize(input)? {
        serde_json::Value::String(ids) => ids,
        serde_json::Value::Number(id) => id.to_string(),
        _ => String::new(),
    };
    Ok(ids
        .split(',')
        .filter_map(|id| id.trim().parse().ok().map(MonMapId))
        .collect())
}

impl MonsterDropsPacket {
    pub fn drops(&self) -> Vec<Drop> {
        self.items.iter().filter_map(DropItem::as_drop).collect()
    }
}

#[derive(Deserialize)]
pub struct MonsterDropsPacket {
    #[serde(rename = "MonMapID", default, deserialize_with = "packet_mon_map_id")]
    pub mon_map_id: Option<MonMapId>,
    #[serde(default, deserialize_with = "fields::values")]
    items: Vec<DropItem>,
}

impl Packet for MonsterDropsPacket {
    const FORMAT: Format = Format::Json;
    const CMD: &'static str = "monsterDrops";
}

#[derive(Deserialize)]
struct DropItem {
    #[serde(rename = "ItemID", default, deserialize_with = "fields::integer")]
    item_id: Option<i32>,
    #[serde(rename = "sName", default, deserialize_with = "fields::text")]
    name: String,
    #[serde(rename = "iQty", default, deserialize_with = "fields::integer")]
    quantity: Option<i32>,
    #[serde(rename = "bVaryQty", default, deserialize_with = "fields::flag")]
    varies: bool,
    #[serde(rename = "iRate", default, deserialize_with = "fields::number")]
    rate: Option<f64>,
    #[serde(rename = "iRateBoosted", default, deserialize_with = "fields::number")]
    boosted_rate: Option<f64>,
    #[serde(rename = "bEventDrop", default, deserialize_with = "fields::flag")]
    event_drop: bool,
    #[serde(rename = "bQuestGated", default, deserialize_with = "fields::flag")]
    quest_gated: bool,
    #[serde(rename = "questGated", default, deserialize_with = "names")]
    gating_quests: Vec<String>,
    #[serde(rename = "questObjective", default, deserialize_with = "names")]
    objective_of: Vec<String>,
    #[serde(rename = "iRty", default, deserialize_with = "fields::integer")]
    rarity: Option<i32>,
    #[serde(rename = "iStk", default, deserialize_with = "fields::integer")]
    max_stack: Option<i32>,
    #[serde(rename = "sReqQuests", default, deserialize_with = "fields::text")]
    required_quests: String,
    #[serde(rename = "sType", default, deserialize_with = "fields::text")]
    category: String,
    #[serde(rename = "bUpg", default, deserialize_with = "fields::flag")]
    member: bool,
    #[serde(rename = "bCoins", default, deserialize_with = "fields::flag")]
    coins: bool,
}

fn names<'de, D: Deserializer<'de>>(input: D) -> Result<Vec<String>, D::Error> {
    Ok(match serde_json::Value::deserialize(input)? {
        serde_json::Value::Array(names) => names
            .into_iter()
            .filter_map(|name| match name {
                serde_json::Value::String(name) if !name.trim().is_empty() => Some(name),
                _ => None,
            })
            .collect(),
        _ => Vec::new(),
    })
}

impl DropItem {
    fn as_drop(&self) -> Option<Drop> {
        let item_id = self.item_id.filter(|id| *id > 0)?;
        let quantity = self.quantity.unwrap_or(1);
        let divisor = if self.varies {
            f64::from(quantity.max(1))
        } else {
            1.0
        };
        let mut required_quest_ids: Vec<i64> = Vec::new();
        for part in self.required_quests.split(',') {
            if let Ok(id) = part.trim().parse::<i64>()
                && id > 0
                && !required_quest_ids.contains(&id)
            {
                required_quest_ids.push(id);
            }
        }
        Some(Drop {
            item_id,
            name: self.name.clone(),
            quantity,
            rate: self.rate.map(|rate| (rate / divisor).min(100.0)),
            boosted_rate: self.boosted_rate.map(|rate| (rate / divisor).min(100.0)),
            event_drop: self.event_drop,
            quest_gated: self.quest_gated
                || !self.gating_quests.is_empty()
                || !required_quest_ids.is_empty(),
            required_quest_ids,
            category: self.category.clone(),
            member: self.member,
            coins: self.coins,
            rarity: self.rarity.filter(|rarity| *rarity > 0),
            max_stack: self.max_stack.filter(|stack| *stack > 0),
            varies: self.varies,
            gating_quests: self.gating_quests.clone(),
            objective_of: self.objective_of.clone(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::MoveToAreaPacket;
    use serde::Deserialize;
    use serde_json::json;

    #[test]
    fn move_to_area_strips_only_the_numeric_room_suffix() {
        for (area, map) in [
            ("battleunderb-27", "battleunderb"),
            ("other-map-1", "other-map"),
            ("chapter-2-27", "chapter-2"),
            ("other-map", "other-map"),
            ("battleon", "battleon"),
        ] {
            let body = json!({"cmd": "moveToArea", "areaId": 42, "areaName": area});
            assert_eq!(MoveToAreaPacket::deserialize(&body).unwrap().map, map);
        }
    }

    #[test]
    fn move_to_area_prefers_a_supplied_string_map_name() {
        for (body, expected) in [
            (
                json!({"strMapName": "chapter-2", "areaName": "other-1"}),
                "chapter-2",
            ),
            (
                json!({"strMapName": "battleon", "areaName": false}),
                "battleon",
            ),
            (json!({"strMapName": null, "areaName": "other-1"}), "other"),
            (json!({}), ""),
        ] {
            assert_eq!(
                MoveToAreaPacket::deserialize(&body).unwrap().map,
                expected,
                "{body}"
            );
        }
    }
}
