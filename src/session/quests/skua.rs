use super::{Inventory, QuestDefinition, QuestId, Quests, Value, integer};
use crate::bridge::paths;
use serde_json::{Value as Json, json};

pub(super) fn read(
    quests: &Quests,
    inventory: &Inventory,
    callback: &str,
    args: &[Value],
) -> Option<Value> {
    let complete = |quest: &QuestDefinition| quests.max_turn_ins(quest, inventory) > 0;
    let row = |quest: &QuestDefinition| {
        let mut data = quest.wire.clone();
        data["status"] = if quests.accepted(quest.id) {
            if complete(quest) {
                QuestDefinition::READY_TO_TURN_IN
            } else {
                QuestDefinition::IN_PROGRESS
            }
            .into()
        } else {
            Json::Null
        };
        data
    };
    let result = match (callback, args) {
        ("skua.activeQuests" | "skua.completedQuests", []) => {
            let completed = callback == "skua.completedQuests";
            Json::Array(
                quests
                    .accepted_quests()
                    .filter(|q| !completed || complete(q))
                    .map(row)
                    .collect(),
            )
        }
        ("flash.getGameObject", [Value::String(path)]) => match path.as_str() {
            name if name.starts_with("uoPref.") => {
                json!(quests.social_preference(name.strip_prefix("uoPref.")?)?)
            }
            paths::ACCESS_LEVEL => json!(quests.access_level()),
            paths::FACTIONS => json!(quests.factions()),
            paths::SHOP_ID => json!(quests.shop().map(|shop| shop.id)),
            paths::SHOP_NAME => json!(quests.shop().map(|shop| &shop.name)),
            paths::SHOP_ITEMS => {
                let items: Vec<_> = quests
                    .shop()
                    .into_iter()
                    .flat_map(|shop| &shop.items)
                    .map(|item| &item.wire)
                    .collect();
                return Some(Value::String(serde_json::to_string(&items).ok()?));
            }
            paths::QUESTS => Json::Object(
                quests
                    .loaded()
                    .map(|q| (q.id.0.to_string(), row(q)))
                    .collect(),
            ),
            _ => {
                let id = path
                    .strip_prefix(paths::QUESTS)?
                    .strip_prefix('.')?
                    .parse()
                    .ok()?;
                quests.get(QuestId(id)).map_or(Json::Null, row)
            }
        },
        ("flash.callGameFunction", [Value::String(function), slot])
            if function == paths::QUEST_VALUE =>
        {
            json!(quests.value(integer(slot)?))
        }
        ("flash.callGameFunction", [Value::String(function), field, bit])
            if function == paths::ACHIEVEMENT =>
        {
            let achieved = match field {
                Value::String(field) => quests.achievement(field, integer(bit)?),
                _ => None,
            };
            json!(achieved.map_or(-1, i32::from))
        }
        _ => return None,
    };
    Some(Value::String(result.to_string()))
}
