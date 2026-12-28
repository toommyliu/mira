use crate::bridge::paths;
use mira_protocol::packet::world::DUNGEON_MOVE;
use std::{collections::HashMap, time::Duration};

use serde::{Deserialize, Deserializer, de::DeserializeOwned};

use crate::{
    bridge::{
        self, BridgeError, Event, Loader, UnboundedSubscription, Value,
        packets::{disconnected, wire},
    },
    domain::{
        self, State,
        combat::Skill,
        drops::{DropItemPacket, GetDropPacket},
        quests::{AcceptQuestPacket, CompleteQuestPacket},
        wait::{self, Waited},
    },
};

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub(crate) enum Condition {
    FullyRested,
    PlayerPosition {
        x: i32,
        y: i32,
        interval_ms: i32,
    },
    CellChange {
        name: String,
        interval_ms: i32,
    },
    MapName {
        map: String,
    },
    MapLoaded {
        interval_ms: i32,
    },
    ActionCooldown {
        action: String,
        interval_ms: i32,
    },
    SkillCooldown {
        skill: Skill,
        interval_ms: i32,
    },
    MonsterDeath,
    MonsterSpawn {
        query: NameOrId,
        interval_ms: i32,
    },
    QuestLoad {
        quest_id: i32,
    },
    QuestRange {
        start_id: i32,
        end_id: i32,
        initial: usize,
    },
    Quest {
        quest_id: i32,
        in_progress: bool,
    },
    ItemEquip {
        query: NameOrId,
    },
    Transfer {
        query: NameOrId,
        house: bool,
        present: bool,
    },
    Drop {
        query: Option<DropQuery>,
        present: bool,
    },
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(untagged)]
pub(crate) enum NameOrId {
    Name(String),
    Id(i32),
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(untagged)]
pub(crate) enum DropQuery {
    Name(String),
    ItemId {
        #[serde(rename = "itemId")]
        item_id: i32,
    },
}

#[derive(Deserialize)]
struct Monster {
    #[serde(flatten)]
    vitals: mira_protocol::model::combat::Vitals,
    #[serde(rename = "strMonName", default)]
    name: String,
    #[serde(rename = "MonID", default, deserialize_with = "integer")]
    id: i32,
    #[serde(rename = "MonMapID", default, deserialize_with = "integer")]
    map_id: i32,
}

#[derive(Deserialize)]
struct Quest {
    #[serde(rename = "QuestID", default, deserialize_with = "integer")]
    id: i32,
}

#[derive(Deserialize)]
struct Item {
    #[serde(rename = "sName", default, deserialize_with = "wire::text")]
    name: String,
    #[serde(rename = "ItemID", default, deserialize_with = "integer")]
    id: i32,
    #[serde(rename = "bEquip", default, deserialize_with = "equipped")]
    equipped: bool,
    #[serde(rename = "iQty", default, deserialize_with = "integer")]
    quantity: i32,
    #[serde(rename = "sType", default, deserialize_with = "class_category")]
    is_class: bool,
}

impl Item {
    fn held(self) -> bool {
        self.quantity > 0 || self.is_class
    }
}

fn class_category<'de, D: Deserializer<'de>>(input: D) -> Result<bool, D::Error> {
    const CLASS: i32 = 14;
    let value = serde_json::Value::deserialize(input)?;
    let Some(category) = value.as_str() else {
        return Ok(value == CLASS);
    };
    let category = category.trim();
    if !category.contains(',') {
        return Ok(category.eq_ignore_ascii_case("Class") || category.parse::<i32>() == Ok(CLASS));
    }

    // Enum.TryParse combines comma-separated names with OR. Only these ItemCategory
    // values can contribute bits to Class without setting any other bit.
    const PARTS: [(&str, i32); 8] = [
        ("Unknown", 0),
        ("Axe", 2),
        ("Gun", 4),
        ("Rifle", 6),
        ("Mace", 8),
        ("Polearm", 10),
        ("Wand", 12),
        ("Class", CLASS),
    ];
    let combined = category.split(',').try_fold(0, |bits, part| {
        let part = part.trim();
        PARTS
            .iter()
            .find(|(name, _)| name.eq_ignore_ascii_case(part))
            .map(|(_, value)| bits | value)
    });
    Ok(combined == Some(CLASS))
}

#[derive(Deserialize)]
struct ActionLock {
    #[serde(default, deserialize_with = "integer")]
    ts: i64,
    #[serde(default, deserialize_with = "integer")]
    cd: i64,
}

fn integer<'de, D: Deserializer<'de>, T: TryFrom<i64>>(input: D) -> Result<T, D::Error> {
    wire::integer(input)?.ok_or_else(|| serde::de::Error::custom("expected an integer"))
}

// Skua's StringBoolConverter accepts only true and 1, including their string forms.
fn equipped<'de, D: Deserializer<'de>>(input: D) -> Result<bool, D::Error> {
    Ok(match serde_json::Value::deserialize(input)? {
        serde_json::Value::String(s) => s == "1" || s.eq_ignore_ascii_case("true"),
        value => value == true || value == 1,
    })
}

fn read<T: DeserializeOwned>(reply: Result<Option<String>, BridgeError>) -> Option<T> {
    serde_json::from_str(&reply.ok()??).ok()
}

fn playing(loader: &impl Loader) -> bool {
    matches!(
        domain::player::state(loader),
        Ok(Some(State::Idle | State::Combat))
    )
}

fn available(loader: &impl Loader, action: &str) -> bool {
    let path = format!("{}{action}", paths::ACTION_LOCKS);
    let Some(lock) = read::<ActionLock>(bridge::flash::get_game_object(loader, &path)) else {
        return false;
    };
    chrono::Utc::now()
        .timestamp_millis()
        .saturating_sub(lock.ts)
        >= lock.cd
}

impl NameOrId {
    #[expect(
        clippy::disallowed_methods,
        reason = "Skua needs the wire decoder for unusual IDs and Unicode name matching"
    )]
    fn spawned(&self, loader: &impl Loader) -> Result<bool, BridgeError> {
        let query = match self {
            Self::Name(name) if name == "*" => Value::Null,
            Self::Name(name) => Value::String(domain::name_key(name)),
            Self::Id(id) => Value::Number(f64::from(*id)),
        };
        if let Value::Bool(ready) = bridge::skua::monster_spawn_ready(loader, query)? {
            return Ok(ready);
        }
        let monsters = read::<Vec<Monster>>(bridge::skua::available_monsters(loader));
        Ok(monsters.is_some_and(|monsters| {
            monsters.iter().any(|monster| {
                !monster.vitals.dead()
                    && match self {
                        Self::Name(name) => name == "*" || domain::same_name(&monster.name, name),
                        Self::Id(id) => monster.id == *id || monster.map_id == *id,
                    }
            })
        }))
    }

    fn items(&self, loader: &impl Loader, path: &str) -> impl Iterator<Item = Item> {
        #[expect(
            clippy::disallowed_methods,
            reason = "Transfers match any stack and equip checks the first exact item"
        )]
        let rows = match self {
            Self::Name(name) => bridge::skua::find_items_by_name(loader, path, name),
            Self::Id(id) => bridge::skua::find_items_by_id(loader, path, *id),
        };
        read::<Vec<Item>>(rows)
            .unwrap_or_default()
            .into_iter()
            .filter(|item| match self {
                Self::Name(name) => name.trim() == name && domain::same_name(&item.name, name),
                Self::Id(id) => item.id == *id,
            })
    }

    fn held(&self, loader: &impl Loader, house: bool) -> bool {
        #[expect(
            clippy::disallowed_methods,
            reason = "House transfers check every matching stack, including zero-quantity classes"
        )]
        if house && let Self::Name(name) = self {
            return name.trim() == name
                && read::<Vec<Item>>(bridge::skua::house_item_stacks(loader, name))
                    .is_some_and(|items| items.into_iter().any(Item::held));
        }
        let path = if house { paths::HOUSE } else { paths::BAG };
        self.items(loader, path).any(Item::held)
    }
}

fn moved(packet: &bridge::Response) -> bool {
    match packet.command() {
        Some("moveToArea" | "gtc" | "mtcid" | DUNGEON_MOVE | "initUserDatas") => true,
        Some("uotls" | "ct" | "cb") => packet.text().contains("strFrame"),
        _ => false,
    }
}

fn player_update(packet: &bridge::Response) -> bool {
    match packet.command() {
        Some("uotls") => true,
        Some("ct" | "cb") => packet.text().contains("\"p\""),
        _ => false,
    }
}

fn holdings_changed(packet: &bridge::Response) -> bool {
    matches!(
        packet.command(),
        Some(
            "bankToInv"
                | "bankFromInv"
                | "bankSwapInv"
                | "loadInventoryBig"
                | "addItems"
                | "forceAddItem"
                | "removeItem"
                | "buyItem"
                | "sellItem"
                | "getDrop"
                | "turnIn"
        )
    )
}

fn target_changed(packet: &bridge::Response) -> bool {
    match packet.command() {
        Some(
            "mtls" | "exitArea" | "cb" | "spcs" | "moveToArea" | "gtc" | "mtcid" | DUNGEON_MOVE,
        ) => true,
        Some("ct" | "uotls") => {
            let text = packet.text();
            text.contains("strFrame") || has_zero_stat(text)
        }
        _ => false,
    }
}

fn has_zero_stat(text: &str) -> bool {
    text.match_indices('0').any(|(i, _)| zero_stat(&text[..i]))
}

// Both JSON and string updates can quote the zero. Check only fields preceding a zero.
fn zero_stat(before_zero: &str) -> bool {
    let value = before_zero.strip_suffix('"').unwrap_or(before_zero);
    let Some(key) = value.trim_end().strip_suffix(':') else {
        return false;
    };
    let key = key.trim_end();
    let key = key.strip_suffix('"').unwrap_or(key);
    key.ends_with("intHP") || key.ends_with("intState")
}

impl Condition {
    pub(super) fn filter(&self) -> Box<dyn Fn(&Event) -> bool> {
        let while_playing = !matches!(
            self,
            Self::MapName { .. } | Self::ActionCooldown { .. } | Self::SkillCooldown { .. }
        );
        let checks_state = while_playing
            && !matches!(
                self,
                Self::MonsterDeath | Self::Quest { .. } | Self::Drop { .. }
            );
        let follows_cell = matches!(
            self,
            Self::CellChange { .. } | Self::PlayerPosition { .. } | Self::MonsterSpawn { .. }
        );
        let change: fn(&bridge::Response) -> bool = match self {
            Self::FullyRested => |packet| {
                player_update(packet)
                    && (packet.text().contains("intHP") || packet.text().contains("intMP"))
            },
            Self::PlayerPosition { .. } => |packet| {
                moved(packet) || (packet.command() == Some("uotls") && packet.text().contains("tx"))
            },
            Self::CellChange { .. } | Self::MapLoaded { .. } => moved,
            Self::MapName { .. } => |packet| packet.is::<domain::player::MoveToAreaPacket>(),
            Self::ActionCooldown { .. } | Self::SkillCooldown { .. } => |_| false,
            Self::MonsterDeath => target_changed,
            Self::MonsterSpawn { .. } => |packet| {
                matches!(
                    packet.command(),
                    Some("respawnMon" | "mtls" | "spcs" | "initMonData")
                ) || moved(packet)
            },
            Self::QuestLoad { .. } | Self::QuestRange { .. } => |packet| {
                matches!(
                    packet.command(),
                    Some("getQuest" | "getQuests" | "getQuests2")
                )
            },
            Self::Quest { .. } => {
                |packet| packet.is::<AcceptQuestPacket>() || packet.is::<CompleteQuestPacket>()
            }
            Self::Drop { .. } => {
                |packet| packet.is::<DropItemPacket>() || packet.is::<GetDropPacket>()
            }
            Self::ItemEquip { .. } => |packet| {
                matches!(
                    packet.command(),
                    Some("equipItem" | "unequipItem" | "wearLoadout" | "updateClass")
                ) || holdings_changed(packet)
            },
            Self::Transfer { .. } => holdings_changed,
        };
        Box::new(move |event| match event {
            Event::ExtensionResponse { packet } => {
                change(packet)
                    || (checks_state
                        && player_update(packet)
                        && packet.text().contains("intState")
                        && has_zero_stat(packet.text()))
            }
            Event::SmartFoxDebug { .. } => follows_cell && domain::world::moves(event),
            _ => while_playing && disconnected(event),
        })
    }

    fn fallback(&self) -> Duration {
        match self {
            // These can change locally between packets, including a monster's clip appearing.
            Self::PlayerPosition { interval_ms, .. }
            | Self::CellChange { interval_ms, .. }
            | Self::MonsterSpawn { interval_ms, .. }
            | Self::MapLoaded { interval_ms }
            | Self::ActionCooldown { interval_ms, .. }
            | Self::SkillCooldown { interval_ms, .. } => {
                Duration::from_millis((*interval_ms).max(1) as u64)
            }
            _ => Duration::from_secs(1),
        }
    }

    fn ready(&self, loader: &impl Loader) -> Result<bool, BridgeError> {
        match self {
            Self::MapName { map } => Ok(bridge::player::get_map(loader)?
                .unwrap_or_default()
                .eq_ignore_ascii_case(map)),
            Self::ActionCooldown { action, .. } => Ok(playing(loader) && available(loader, action)),
            Self::SkillCooldown { skill, .. } => {
                bridge::combat::can_use_skill(loader, skill.index())
            }
            Self::MonsterDeath => bridge::skua::monster_death(loader),
            Self::MonsterSpawn { query, .. } => query.spawned(loader),
            Self::QuestRange {
                start_id,
                end_id,
                initial,
            } => {
                if let Value::Bool(ready) =
                    bridge::skua::quest_range_ready(loader, *start_id, *end_id, *initial as f64)?
                {
                    return Ok(ready);
                }
                let tree = read::<HashMap<i32, Quest>>(bridge::flash::get_game_object(
                    loader,
                    paths::QUESTS,
                ))
                .unwrap_or_default();
                Ok(tree.len() > *initial
                    || tree.values().any(|q| (*start_id..=*end_id).contains(&q.id)))
            }
            Self::Quest {
                quest_id,
                in_progress,
            } => bridge::skua::quest_ready(loader, *quest_id, *in_progress),
            Self::Drop { query, present } => {
                let query = match query {
                    Some(DropQuery::Name(name)) if name.trim() == name => {
                        Value::String(name.clone())
                    }
                    Some(DropQuery::ItemId { item_id }) => Value::Number(f64::from(*item_id)),
                    _ => Value::Null,
                };
                bridge::skua::drop_ready(loader, query, *present)
            }
            Self::FullyRested => {
                if let Value::Bool(ready) = bridge::skua::rest_ready(loader)? {
                    return Ok(ready);
                }
                // Keep the wire decoder's rules for noncanonical mana values.
                let mana: i32 =
                    read::<serde_json::Value>(bridge::flash::get_game_object(loader, paths::MANA))
                        .and_then(|value| integer(value).ok())
                        .unwrap_or_default();
                Ok(mana >= bridge::player::get_max_mp(loader)?)
            }
            _ if !playing(loader) => Ok(true),
            Self::PlayerPosition { x, y, .. } => {
                let point = bridge::player::get_position(loader)?;
                let coordinate = |index: usize| match &point {
                    Value::List(axes) => match axes.get(index) {
                        Some(Value::Number(n)) => wire::whole::<i32>(*n).unwrap_or_default(),
                        _ => 0,
                    },
                    _ => 0,
                };
                Ok(coordinate(0) == *x && coordinate(1) == *y)
            }
            Self::CellChange { name, .. } => Ok(bridge::player::get_cell(loader)?
                .unwrap_or_default()
                .eq_ignore_ascii_case(name)),
            Self::MapLoaded { .. } => bridge::skua::map_loaded(loader),
            Self::QuestLoad { quest_id } => {
                let path = format!("{}.{quest_id}", paths::QUESTS);
                Ok(read::<Quest>(bridge::flash::get_game_object(loader, &path))
                    .is_some_and(|q| q.id == *quest_id))
            }
            Self::ItemEquip { query } => Ok(query
                .items(loader, paths::BAG)
                .next()
                .map_or(matches!(query, NameOrId::Name(_)), |item| item.equipped)),
            Self::Transfer {
                query,
                house,
                present,
            } => Ok(query.held(loader, *house) == *present),
        }
    }

    pub(super) async fn wait(
        &self,
        loader: &impl Loader,
        events: UnboundedSubscription,
        timeout_ms: Option<u64>,
    ) -> Result<bool, BridgeError> {
        let waited = wait::until(
            events.into(),
            timeout_ms.map(Duration::from_millis),
            self.fallback(),
            |_| true,
            || Ok(self.ready(loader)?.then_some(())),
        )
        .await?;
        Ok(waited != Waited::TimedOut)
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;
    use tokio::{
        pin,
        time::{Instant, timeout},
    };

    use super::*;
    use crate::{
        bridge::Events,
        domain::testing::{FakeLoader, packet},
    };

    #[tokio::test(start_paused = true)]
    async fn built_in_waits_ignore_unrelated_traffic_and_check_once_per_batch() {
        for (query, change, callback, before, after) in [
            (
                json!({"kind":"questLoad","questId":12}),
                json!({"cmd":"getQuests"}),
                "flash.getGameObject",
                r#"{"QuestID":13}"#,
                r#"{"QuestID":"12"}"#,
            ),
            (
                json!({"kind":"itemEquip","query":"hAt"}),
                json!({"cmd":"equipItem"}),
                "skua.findItemsByName",
                r#"[{"sName":"Hat","bEquip":0}]"#,
                r#"[{"sName":"Hat","bEquip":"1"}]"#,
            ),
            (
                json!({"kind":"transfer","query":5,"house":false,"present":true}),
                json!({"cmd":"bankToInv"}),
                "skua.findItemsById",
                "[]",
                r#"[{"ItemID":"5","iQty":"1"}]"#,
            ),
            (
                json!({"kind":"transfer","query":5,"house":true,"present":false}),
                json!({"cmd":"bankFromInv"}),
                "skua.findItemsById",
                r#"[{"ItemID":5,"iQty":1}]"#,
                "[]",
            ),
            (
                json!({"kind":"cellChange","name":"ENTER","intervalMs":100}),
                json!(["uotls", "-1", "Hero", "strFrame:Enter,strPad:Left"]),
                "player.getCell",
                "Start",
                "Enter",
            ),
        ] {
            let mut rows = [before, after].into_iter();
            let loader = FakeLoader::new(move |name, _| {
                if name == "player.getAvatarState" {
                    return Ok(Value::Number(1.0));
                }
                assert_eq!(name, callback);
                Ok(Value::String(rows.next().unwrap().into()))
            });
            let condition: Condition = serde_json::from_value(query).unwrap();
            let events = Events::default();
            let wait = condition.wait(
                &loader,
                events.subscribe_unbounded(condition.filter()),
                None,
            );
            pin!(wait);
            let short = Duration::from_millis(10);
            assert!(timeout(short, &mut wait).await.is_err());
            events.publish(&packet(json!({"cmd":"ct","m":{"9":{"intHP":0}}})));
            events.publish(&packet(
                json!({"cmd":"uotls","unm":"Rival","o":{"intState":1}}),
            ));
            assert!(timeout(short, &mut wait).await.is_err());
            assert_eq!(loader.total_calls(), 2);
            for _ in 0..4 {
                events.publish(&packet(change.clone()));
            }
            assert_eq!(
                timeout(short, wait).await.unwrap(),
                Ok(true),
                "{condition:?}"
            );
            assert_eq!(loader.total_calls(), 4);
        }
    }

    #[test]
    fn skua_lookups_preserve_overload_and_matching_rules() {
        let loader = FakeLoader::new(|name, args| {
            Ok(match name {
                "player.getAvatarState" => Value::Number(2.0),
                "skua.monsterSpawnReady" => Value::Null,
                "skua.availableMonsters" => Value::String(
                    r#"[{"MonMapID":8,"MonID":"9","strMonName":"Wisp"},
                        {"MonMapID":11,"strMonName":"Rät","intState":2,"intHP":0}]"#
                        .into(),
                ),
                "skua.questRangeReady" => Value::Null,
                "flash.getGameObject" => {
                    assert_eq!(args, &[Value::String("world.questTree".into())]);
                    Value::String(r#"{"12":{"QuestID":" 12 "}}"#.into())
                }
                "skua.findItemsByName" | "skua.findItemsById" => {
                    assert_eq!(args[0], Value::String("world.myAvatar.items".into()));
                    Value::String(r#"[{"ItemID":5,"sName":" Hat ","bEquip":0,"iQty":0},
                    {"ItemID":5,"sName":"Hat","bEquip":1,"iQty":1},{"ItemID":6,"sName":"Mage","sType":"Class"}]"#.into())
                }
                other => panic!("{other}"),
            })
        });
        for (query, expected) in [
            (
                json!({"kind":"monsterSpawn","query":"rät","intervalMs":100}),
                false,
            ),
            (
                json!({"kind":"monsterSpawn","query":"*","intervalMs":100}),
                true,
            ),
            (
                json!({"kind":"monsterSpawn","query":" * ","intervalMs":100}),
                false,
            ),
            (
                json!({"kind":"monsterSpawn","query":8,"intervalMs":100}),
                true,
            ),
            (
                json!({"kind":"monsterSpawn","query":9,"intervalMs":100}),
                true,
            ),
            (
                json!({"kind":"monsterSpawn","query":10,"intervalMs":100}),
                false,
            ),
            (
                json!({"kind":"questRange","startId":10,"endId":12,"initial":1}),
                true,
            ),
            (
                json!({"kind":"questRange","startId":10,"endId":11,"initial":1}),
                false,
            ),
            (json!({"kind":"itemEquip","query":"Missing"}), true),
            (json!({"kind":"itemEquip","query":3}), false),
            (json!({"kind":"itemEquip","query":"Hat"}), false),
            (json!({"kind":"itemEquip","query":5}), false),
            (
                json!({"kind":"transfer","query":" Hat ","house":false,"present":true}),
                false,
            ),
            (
                json!({"kind":"transfer","query":"hat","house":false,"present":true}),
                true,
            ),
            (
                json!({"kind":"transfer","query":6,"house":false,"present":true}),
                true,
            ),
        ] {
            let condition: Condition = serde_json::from_value(query).unwrap();
            let before = loader.total_calls();
            assert_eq!(condition.ready(&loader), Ok(expected), "{condition:?}");
            assert_eq!(loader.total_calls() - before, 2);
        }
    }

    #[test]
    fn transfers_recognize_skuas_zero_quantity_class_categories() {
        for (category, held) in [
            (json!(" +014 "), true),
            (json!(14), true),
            (json!(" Axe, waND "), true),
            (json!("Class, Unknown"), true),
            (json!("Class, Sword"), false),
            (json!("Class, 0"), false),
            (json!("Class,"), false),
            (json!("14.0"), false),
        ] {
            let rows = json!([{"ItemID":"7","iQty":0,"sType":category}]).to_string();
            let loader = FakeLoader::new(move |name, _| {
                Ok(match name {
                    "player.getAvatarState" => Value::Number(1.0),
                    "skua.findItemsById" => Value::String(rows.clone()),
                    other => panic!("{other}"),
                })
            });
            for present in [true, false] {
                let wait = Condition::Transfer {
                    query: NameOrId::Id(7),
                    house: false,
                    present,
                };
                assert_eq!(wait.ready(&loader), Ok(held == present), "{category}");
            }
            assert_eq!(loader.total_calls(), 4);
        }
    }

    #[test]
    fn house_transfers_check_all_matching_stacks_in_one_read() {
        let loader = FakeLoader::new(|name, args| {
            Ok(match name {
                "player.getAvatarState" => Value::Number(1.0),
                "skua.houseItemStacks" => {
                    assert_eq!(args, &[Value::String("chair".into())]);
                    Value::String(r#"[{"iQty":0},{"iQty":"1"}]"#.into())
                }
                other => panic!("{other}"),
            })
        });
        let ready = |name: &str, present| {
            Condition::Transfer {
                query: NameOrId::Name(name.into()),
                house: true,
                present,
            }
            .ready(&loader)
        };
        assert_eq!(ready("chair", true), Ok(true));
        assert_eq!(ready("chair", false), Ok(false));
        assert_eq!(loader.total_calls(), 4);
        assert_eq!(ready(" chair ", true), Ok(false));
        assert_eq!(loader.total_calls(), 5);
    }

    #[tokio::test(start_paused = true)]
    async fn a_monster_can_appear_locally_after_the_last_movement_packet() {
        let mut snapshots = [false, false, true].into_iter();
        let loader = FakeLoader::new(move |name, args| {
            assert_eq!(name, "skua.monsterSpawnReady");
            assert_eq!(args, &[Value::Number(8.0)]);
            Ok(Value::Bool(snapshots.next().unwrap()))
        });
        let condition = Condition::MonsterSpawn {
            query: NameOrId::Id(8),
            interval_ms: 40,
        };
        let events = Events::default();
        let wait = condition.wait(
            &loader,
            events.subscribe_unbounded(condition.filter()),
            None,
        );
        pin!(wait);
        assert!(timeout(Duration::from_millis(5), &mut wait).await.is_err());
        events.publish(&packet(json!({"cmd":"moveToArea"})));
        let moved = Instant::now();
        assert_eq!(
            timeout(Duration::from_millis(50), wait).await.unwrap(),
            Ok(true)
        );
        assert_eq!(moved.elapsed(), Duration::from_millis(40));
        assert_eq!(loader.total_calls(), 3);
    }

    #[tokio::test(start_paused = true)]
    async fn resting_rechecks_health_and_mana_once_per_update() {
        let mut states = [Value::Bool(false), Value::Bool(false), Value::Null].into_iter();
        let loader = FakeLoader::new(move |name, args| {
            Ok(match name {
                "skua.restReady" => states.next().unwrap(),
                "flash.getGameObject" => {
                    assert_eq!(
                        args,
                        &[Value::String("world.myAvatar.objData.intMP".into())]
                    );
                    Value::String(r#"" 5 ""#.into())
                }
                "player.getMaxMp" => Value::Number(5.0),
                other => panic!("{other}"),
            })
        });
        let events = Events::default();
        let condition = Condition::FullyRested;
        let wait = condition.wait(
            &loader,
            events.subscribe_unbounded(condition.filter()),
            None,
        );
        pin!(wait);
        let short = Duration::from_millis(10);
        assert!(timeout(short, &mut wait).await.is_err());
        assert_eq!(loader.total_calls(), 1);
        events.publish(&packet(json!(["uotls", "-1", "Hero", "intHP:10"])));
        assert!(timeout(short, &mut wait).await.is_err());
        assert_eq!(loader.total_calls(), 2);
        events.publish(&packet(json!({"cmd":"ct","p":{"Hero":{"intMP":5}}})));
        assert_eq!(timeout(short, wait).await.unwrap(), Ok(true));
        assert_eq!(loader.total_calls(), 5);
    }

    #[test]
    fn local_predicates_preserve_coordinate_defaults_and_lock_values() {
        let mut locks = [
            None,
            Some(r#"{"cd":"bad"}"#),
            Some("{}"),
            Some(r#"{"ts":"1","cd":"50"}"#),
        ]
        .into_iter();
        let loader = FakeLoader::new(move |name, _| {
            Ok(match name {
                "player.getAvatarState" => Value::Number(1.0),
                "player.getMap" => Value::String("Town".into()),
                "player.getPosition" => Value::List(vec![Value::Number(10.5), Value::Number(20.0)]),
                "flash.getGameObject" => locks
                    .next()
                    .unwrap()
                    .map_or(Value::Null, |s| Value::String(s.into())),
                other => panic!("{other}"),
            })
        });
        assert_eq!(
            Condition::MapName { map: "town".into() }.ready(&loader),
            Ok(true)
        );
        let position = Condition::PlayerPosition {
            x: 0,
            y: 20,
            interval_ms: 100,
        };
        assert_eq!(position.ready(&loader), Ok(true));
        assert_eq!(loader.total_calls(), 3);
        let action = Condition::ActionCooldown {
            action: "tfer".into(),
            interval_ms: 100,
        };
        for ready in [false, false, true, true] {
            assert_eq!(action.ready(&loader), Ok(ready));
        }
        assert_eq!(loader.total_calls(), 11);
    }

    #[tokio::test(start_paused = true)]
    async fn time_based_conditions_keep_their_interval_and_check_at_the_deadline() {
        for (query, calls) in [
            (
                json!({"kind":"playerPosition","x":10,"y":21,"intervalMs":40}),
                8,
            ),
            (json!({"kind":"mapLoaded","intervalMs":40}), 8),
            (
                json!({"kind":"actionCooldown","action":"doIA","intervalMs":40}),
                8,
            ),
            (json!({"kind":"skillCooldown","skill":2,"intervalMs":40}), 4),
        ] {
            let loader = FakeLoader::new(|name, args| {
                Ok(match name {
                    "player.getAvatarState" => Value::Number(1.0),
                    "player.getPosition" => {
                        Value::List(vec![Value::Number(10.0), Value::Number(20.0)])
                    }
                    "flash.getGameObject" => {
                        assert_eq!(args, &[Value::String("world.lock.doIA".into())]);
                        Value::String(r#"{"ts":0,"cd":9000000000000}"#.into())
                    }
                    "combat.canUseSkill" => {
                        assert_eq!(args, &[Value::Number(2.0)]);
                        Value::Bool(false)
                    }
                    "skua.mapLoaded" => Value::Bool(false),
                    other => panic!("{other}"),
                })
            });
            let condition: Condition = serde_json::from_value(query).unwrap();
            let events = Events::default();
            let start = Instant::now();
            let subscription = events.subscribe_unbounded(condition.filter());
            assert_eq!(
                condition.wait(&loader, subscription, Some(95)).await,
                Ok(false)
            );
            assert_eq!(start.elapsed(), Duration::from_millis(95));
            assert_eq!(loader.total_calls(), calls);
        }
    }

    #[tokio::test(start_paused = true)]
    async fn death_wakes_a_pending_spawn_but_does_not_finish_a_cooldown_or_map_search() {
        let events = Events::default();
        let mut alive = true;
        let loader = FakeLoader::new(move |name, _| {
            Ok(match name {
                "skua.monsterSpawnReady" => Value::Bool(!std::mem::take(&mut alive)),
                "player.getAvatarState" => Value::Number(0.0),
                "combat.canUseSkill" => Value::Bool(false),
                "player.getMap" => Value::Null,
                other => panic!("{other}"),
            })
        });
        let condition = Condition::MonsterSpawn {
            query: NameOrId::Id(8),
            interval_ms: 100,
        };
        let wait = condition.wait(
            &loader,
            events.subscribe_unbounded(condition.filter()),
            None,
        );
        pin!(wait);
        let short = Duration::from_millis(10);
        assert!(timeout(short, &mut wait).await.is_err());
        events.publish(&packet(json!({"cmd":"ct","p":{"Hero":{"intState":0}}})));
        assert_eq!(timeout(short, wait).await.unwrap(), Ok(true));
        assert_eq!(loader.total_calls(), 2);

        for query in [
            json!({"kind":"mapName","map":"Town"}),
            json!({"kind":"actionCooldown","action":"tfer","intervalMs":100}),
            json!({"kind":"skillCooldown","skill":2,"intervalMs":100}),
        ] {
            let condition: Condition = serde_json::from_value(query).unwrap();
            let subscription = events.subscribe_unbounded(condition.filter());
            events.publish(&Event::Connection {
                status: "OnConnectionLost".into(),
            });
            assert_eq!(
                condition.wait(&loader, subscription, Some(50)).await,
                Ok(false)
            );
        }
        assert_eq!(loader.total_calls(), 8);
    }

    #[tokio::test(start_paused = true)]
    async fn waits_recheck_the_game_after_a_batch_of_relevant_packets() {
        for (query, change, callback) in [
            (
                json!({"kind":"monsterSpawn","query":" wisp ","intervalMs":1000}),
                json!(["respawnMon", "-1", "8"]),
                "skua.monsterSpawnReady",
            ),
            (
                json!({"kind":"monsterDeath"}),
                json!({"cmd":"ct","m":{"9":{"intState":0}}}),
                "skua.monsterDeath",
            ),
            (
                json!({"kind":"questRange","startId":10,"endId":12,"initial":1}),
                json!({"cmd":"getQuests2"}),
                "skua.questRangeReady",
            ),
            (
                json!({"kind":"quest","questId":9,"inProgress":true}),
                json!({"cmd":"acceptQuest"}),
                "skua.questReady",
            ),
            (
                json!({"kind":"quest","questId":9,"inProgress":false}),
                json!({"cmd":"ccqr"}),
                "skua.questReady",
            ),
            (
                json!({"kind":"drop","query":{"itemId":9},"present":true}),
                json!({"cmd":"dropItem"}),
                "skua.dropReady",
            ),
            (
                json!({"kind":"drop","query":"Ore","present":false}),
                json!({"cmd":"getDrop"}),
                "skua.dropReady",
            ),
        ] {
            let mut checks = 0;
            let loader = FakeLoader::new(move |name, _| {
                assert_eq!(name, callback);
                checks += 1;
                Ok(Value::Bool(checks == 3))
            });
            let condition: Condition = serde_json::from_value(query).unwrap();
            let events = Events::default();
            let wait = condition.wait(
                &loader,
                events.subscribe_unbounded(condition.filter()),
                None,
            );
            pin!(wait);
            let short = Duration::from_millis(50);
            assert!(timeout(short, &mut wait).await.is_err());
            events.publish(&packet(
                json!({"cmd":"ct","m":{"9":{"intState":2,"intHP":50}}}),
            ));
            assert!(timeout(short, &mut wait).await.is_err());
            assert_eq!(loader.total_calls(), 1);
            for _ in 0..4 {
                events.publish(&packet(change.clone()));
            }
            assert!(timeout(short, &mut wait).await.is_err());
            assert_eq!(loader.total_calls(), 2);
            events.publish(&packet(change));
            assert_eq!(timeout(short, wait).await.unwrap(), Ok(true));
            assert_eq!(loader.total_calls(), 3);
        }
    }

    #[tokio::test(start_paused = true)]
    async fn target_loss_wakes_the_wait_before_the_fallback() {
        for body in [
            json!({"cmd":"ct","p":{"Hero":{"intState":0}}}),
            json!({"cmd":"ct","p":{"Rival":{"intState":"0"}}}),
            json!({"cmd":"ct","m":{"9":{"intState":2,"intHP":0}}}),
            json!({"cmd":"cb","p":{"Rival":{"intHP":0}}}),
            json!({"cmd":"uotls","unm":"Rival","o":{"intState":0}}),
            json!({"cmd":"uotls","unm":"Rival","o":{"strFrame":"r2"}}),
            json!(["uotls", "-1", "Rival", "intState:0"]),
            json!(["uotls", "-1", "Rival", "strFrame:r2,strPad:Left"]),
            json!(["exitArea", "-1", "4", "Rival"]),
            json!(["spcs", "-1", "9", "52"]),
            json!({"cmd":"moveToArea","areaName":"battleon-1"}),
            json!(["gtc", "-1", "r2", "Left"]),
            json!(["mtcid", "-1", "42"]),
            json!(["dungeonMTC", "-1", "true", "r2,Left"]),
            json!({"cmd":"mtls","id":9,"o":{"intHP":0}}),
            json!(["mtls", "-1", "9", "intHP:0"]),
        ] {
            let mut checked = false;
            let loader = FakeLoader::new(move |name, _| {
                assert_eq!(name, "skua.monsterDeath");
                Ok(Value::Bool(std::mem::replace(&mut checked, true)))
            });
            let events = Events::default();
            let condition = Condition::MonsterDeath;
            let wait = condition.wait(
                &loader,
                events.subscribe_unbounded(condition.filter()),
                None,
            );
            pin!(wait);
            let short = Duration::from_millis(50);
            assert!(timeout(short, &mut wait).await.is_err());
            events.publish(&packet(body.clone()));
            assert!(matches!(timeout(short, wait).await, Ok(Ok(true))), "{body}");
            assert_eq!(loader.total_calls(), 2, "{body}");
        }
    }

    #[test]
    fn target_loss_accepts_spaced_updates_and_ignores_other_zeros() {
        let wants = Condition::MonsterDeath.filter();
        for (body, expected) in [
            (r#"{"intMP":0,"intHP":100,"intState":2}"#, false),
            (r#"{"intHP" : "0"}"#, true),
            (r#"{"intState" : 0}"#, true),
        ] {
            let packet =
                format!(r#"{{"type":"json","dataObj":{{"cmd":"ct","p":{{"Hero":{body}}}}}}}"#);
            assert_eq!(
                wants(&Event::ExtensionResponse {
                    packet: packet.into()
                }),
                expected
            );
        }
    }

    #[test]
    fn quest_and_drop_waits_skip_room_combat_updates() {
        let events = Events::default();
        for condition in [
            Condition::Quest {
                quest_id: 42,
                in_progress: true,
            },
            Condition::Drop {
                query: Some(DropQuery::Name("*".into())),
                present: true,
            },
        ] {
            let subscription = events.subscribe_unbounded(condition.filter());
            events.publish(&packet(
                json!({"cmd":"ct","p":{"Rival":{"intState":2,"intHP":50}}}),
            ));
            events.publish(&packet(
                json!({"cmd":"uotls","unm":"Rival","o":{"intState":1}}),
            ));
            assert_eq!(subscription.pending(), 0);
        }
    }

    #[tokio::test(start_paused = true)]
    async fn local_target_changes_and_timeouts_do_not_need_packets() {
        for (ms, expected, calls) in [(Some(0), false, 1), (Some(140), false, 2), (None, true, 3)] {
            let mut checks = 0;
            let loader = FakeLoader::new(move |name, _| {
                assert_eq!(name, "skua.monsterDeath");
                checks += 1;
                Ok(Value::Bool(checks == 3))
            });
            let events = Events::default();
            let condition = Condition::MonsterDeath;
            let start = Instant::now();
            let result = condition
                .wait(&loader, events.subscribe_unbounded(condition.filter()), ms)
                .await;
            assert_eq!(result, Ok(expected));
            assert_eq!(start.elapsed(), Duration::from_millis(ms.unwrap_or(2000)));
            assert_eq!(loader.total_calls(), calls);
        }
    }

    #[tokio::test(start_paused = true)]
    async fn disconnect_ends_an_unbounded_wait_without_another_game_call() {
        let loader = FakeLoader::new(|_, _| Ok(Value::Bool(false)));
        let events = Events::default();
        let condition = Condition::MonsterDeath;
        let subscription = events.subscribe_unbounded(condition.filter());
        events.publish(&Event::Connection {
            status: "OnConnectionLost".into(),
        });
        assert_eq!(condition.wait(&loader, subscription, None).await, Ok(true));
        assert_eq!(loader.total_calls(), 0);
    }

    #[test]
    fn only_a_bare_star_matches_any_spawn() {
        for (query, expected) in [
            ("*", Value::Null),
            (" * ", Value::String("*".into())),
            (" WISP ", Value::String("wisp".into())),
        ] {
            let loader = FakeLoader::new(move |name, args| {
                assert_eq!(name, "skua.monsterSpawnReady");
                assert_eq!(args, std::slice::from_ref(&expected));
                Ok(Value::Bool(false))
            });
            assert_eq!(NameOrId::Name(query.into()).spawned(&loader), Ok(false));
            assert_eq!(loader.total_calls(), 1);
        }
    }

    #[test]
    fn drop_queries_distinguish_the_wildcard_from_a_padded_name() {
        for (query, expected) in [
            (json!(" Ore "), Value::Null),
            (json!(" * "), Value::Null),
            (json!("*"), Value::String("*".into())),
            (json!("Ore"), Value::String("Ore".into())),
            (json!({"itemId":9}), Value::Number(9.0)),
        ] {
            let loader = FakeLoader::new(move |name, args| {
                assert_eq!(name, "skua.dropReady");
                assert_eq!(args, &[expected.clone(), Value::Bool(true)]);
                Ok(Value::Bool(false))
            });
            let condition: Condition =
                serde_json::from_value(json!({"kind":"drop","query":query,"present":true}))
                    .unwrap();
            assert_eq!(condition.ready(&loader), Ok(false));
            assert_eq!(loader.total_calls(), 1);
        }
    }
}
