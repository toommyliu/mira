use serde::Deserialize;

use super::{
    automation::Change,
    calls::{CallResult, ScriptRun},
};
use crate::{
    automation::{
        boosts::BoostConfig,
        config::{BoostPatch, DropPatch, QuestPatch},
        drops::DropConfig,
        quests::{QuestConfig, Registered},
        register_items,
        settings::Automation,
        unregister_items,
    },
    domain::inventory::ItemQuery,
};

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(
    tag = "op",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub(crate) enum QuestRequest {
    Register {
        quests: Vec<Registered>,
        #[serde(default)]
        temporary: bool,
    },
    Unregister {
        quest_ids: Vec<i32>,
    },
    UnregisterAll,
    Registered,
    Config,
    Configure(Change<QuestPatch>),
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(
    tag = "op",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub(crate) enum ItemRequest<P> {
    Register {
        items: Vec<ItemQuery>,
        #[serde(default)]
        temporary: bool,
    },
    Unregister {
        items: Vec<ItemQuery>,
    },
    UnregisterAll,
    Registered,
    Config,
    Configure(Change<P>),
}

pub(crate) type DropRequest = ItemRequest<DropPatch>;
pub(crate) type BoostRequest = ItemRequest<BoostPatch>;

pub(super) fn serve_quests(
    automation: &Automation,
    run: ScriptRun,
    request: QuestRequest,
) -> CallResult {
    Ok(match request {
        QuestRequest::Register { quests, temporary } => reply!((), {
            automation.edit_quests(run.owner(temporary), |state| state.register(quests));
        }),
        QuestRequest::Unregister { quest_ids } => reply!((), {
            automation.edit_quests(run.owner(false), |state| state.unregister(&quest_ids));
        }),
        QuestRequest::UnregisterAll => reply!((), {
            automation.edit_quests(run.owner(false), |state| state.quests.clear());
        }),
        QuestRequest::Registered => reply!(Vec<Registered>, automation.quests().quests),
        QuestRequest::Config => reply!(QuestConfig, automation.quests().config),
        QuestRequest::Configure(Change { patch, temporary }) => {
            reply!(
                QuestConfig,
                automation.edit_quests(run.owner(temporary), |state| {
                    patch.apply(&mut state.config)
                })
            )
        }
    })
}

pub(super) fn serve_drops(
    automation: &Automation,
    run: ScriptRun,
    request: DropRequest,
) -> CallResult {
    Ok(match request {
        DropRequest::Register { items, temporary } => reply!((), {
            automation.edit_drops(run.owner(temporary), |state| {
                register_items(&mut state.items, items)
            });
        }),
        DropRequest::Unregister { items } => reply!((), {
            automation.edit_drops(run.owner(false), |state| {
                unregister_items(&mut state.items, &items)
            });
        }),
        DropRequest::UnregisterAll => reply!((), {
            automation.edit_drops(run.owner(false), |state| state.items.clear());
        }),
        DropRequest::Registered => reply!(Vec<ItemQuery>, automation.drops().items),
        DropRequest::Config => reply!(DropConfig, automation.drops().config),
        DropRequest::Configure(Change { patch, temporary }) => {
            reply!(
                DropConfig,
                automation.edit_drops(run.owner(temporary), |state| {
                    patch.apply(&mut state.config)
                })
            )
        }
    })
}

pub(super) fn serve_boosts(
    automation: &Automation,
    run: ScriptRun,
    request: BoostRequest,
) -> CallResult {
    Ok(match request {
        BoostRequest::Register { items, temporary } => reply!((), {
            automation.edit_boosts(run.owner(temporary), |state| {
                register_items(&mut state.items, items)
            });
        }),
        BoostRequest::Unregister { items } => reply!((), {
            automation.edit_boosts(run.owner(false), |state| {
                unregister_items(&mut state.items, &items)
            });
        }),
        BoostRequest::UnregisterAll => reply!((), {
            automation.edit_boosts(run.owner(false), |state| state.items.clear());
        }),
        BoostRequest::Registered => reply!(Vec<ItemQuery>, automation.boosts().items),
        BoostRequest::Config => reply!(BoostConfig, automation.boosts().config),
        BoostRequest::Configure(Change { patch, temporary }) => {
            reply!(
                BoostConfig,
                automation.edit_boosts(run.owner(temporary), |state| {
                    patch.apply(&mut state.config)
                })
            )
        }
    })
}

#[cfg(test)]
mod tests {
    use serde::de::DeserializeOwned;
    use serde_json::json;

    use super::*;
    use crate::ids::RunId;

    fn request<T: DeserializeOwned>(value: serde_json::Value) -> T {
        serde_json::from_value(value).unwrap()
    }

    #[test]
    fn quests_register_once_and_a_second_registration_replaces_the_reward() {
        let automation = Automation::default();
        let serve =
            |value| serve_quests(&automation, ScriptRun::Mira(RunId(1)), request(value)).unwrap();
        for quests in [
            json!([
                { "questId": 7, "rewardItemId": 50 },
                { "questId": 8, "rewardItemId": 50 },
                { "questId": 0 },
            ]),
            json!([
                { "questId": 8, "rewardItemId": 51 },
                { "questId": 7, "rewardItemId": null },
            ]),
        ] {
            serve(json!({ "op": "register", "quests": quests }));
        }
        assert_eq!(
            serve(json!({ "op": "registered" })),
            json!([
                { "questId": 7, "rewardItemId": null },
                { "questId": 8, "rewardItemId": 51 },
            ])
        );
        serve(json!({ "op": "unregister", "questIds": [7, 99] }));
        assert_eq!(automation.quests().quests.len(), 1);
    }

    #[test]
    fn items_match_names_ignoring_case_and_ids_separately_and_leave_sound_marks() {
        let automation = Automation::default();
        let marked = vec![
            ItemQuery::Name("Gem".into()),
            ItemQuery::ItemId { item_id: 5 },
        ];
        automation.update_drops(|state| state.sounds = marked.clone());
        let serve =
            |value| serve_drops(&automation, ScriptRun::Mira(RunId(1)), request(value)).unwrap();
        serve(json!({ "op": "register", "items": ["Gem", " gem ", { "itemId": 5 }, ""] }));
        assert_eq!(
            serve(json!({ "op": "registered" })),
            json!(["Gem", { "itemId": 5 }])
        );
        serve(json!({ "op": "unregister", "items": ["GEM"] }));
        assert_eq!(
            serve(json!({ "op": "registered" })),
            json!([{ "itemId": 5 }])
        );
        serve(json!({ "op": "unregisterAll" }));
        assert!(automation.drops().items.is_empty());
        assert_eq!(automation.drops().sounds, marked);
    }

    #[test]
    fn session_calls_can_keep_remove_or_replace_script_registrations() {
        let tab = Automation::default();
        let run = RunId(1);
        let quests = |value| serve_quests(&tab, ScriptRun::Mira(run), request(value)).unwrap();
        let drops = |value| serve_drops(&tab, ScriptRun::Mira(run), request(value)).unwrap();
        let boosts = |value| serve_boosts(&tab, ScriptRun::Mira(run), request(value)).unwrap();
        drops(json!({ "op": "register", "items": ["Ore"] }));
        boosts(json!({ "op": "register", "items": ["Gold Boost"] }));
        quests(json!({
            "op": "register", "temporary": true, "quests": [{ "questId": 7, "rewardItemId": 5 }]
        }));
        drops(json!({ "op": "register", "temporary": true, "items": ["Gem", "Ore"] }));
        drops(
            json!({ "op": "configure", "temporary": true, "enabled": false, "rejectOthers": true }),
        );
        boosts(json!({ "op": "register", "temporary": true, "items": ["XP Boost"] }));

        let quest = Registered {
            quest_id: 7,
            reward_item_id: Some(10),
        };
        quests(json!({ "op": "register", "quests": [quest] }));
        drops(json!({ "op": "register", "temporary": false, "items": ["Gem"] }));
        drops(json!({ "op": "unregister", "items": ["ore"] }));
        let reply = drops(json!({ "op": "configure", "enabled": true, "acceptAc": true }));
        assert_eq!(reply["rejectOthers"], true);
        boosts(json!({ "op": "unregisterAll" }));

        let check = || {
            assert_eq!(tab.quests().quests, [quest]);
            assert_eq!(json!(tab.drops().items), json!(["Gem"]));
            assert!(tab.drops().config.enabled && tab.drops().config.accept_ac);
            assert!(tab.boosts().items.is_empty());
        };
        check();
        tab.end_run(run);
        check();
        assert!(!tab.drops().config.reject_others);
    }

    #[test]
    fn configure_changes_only_the_given_fields_and_keeps_registrations() {
        let automation = Automation::default();
        let boosts =
            |value| serve_boosts(&automation, ScriptRun::Mira(RunId(1)), request(value)).unwrap();
        let drops =
            |value| serve_drops(&automation, ScriptRun::Mira(RunId(1)), request(value)).unwrap();
        boosts(json!({ "op": "register", "items": ["XP Boost"] }));
        assert_eq!(
            boosts(json!({ "op": "configure", "enabled": false })),
            json!({ "enabled": false })
        );
        assert_eq!(automation.boosts().items.len(), 1);
        assert_eq!(
            drops(json!({ "op": "configure", "acceptAc": true, "rejectOthers": true })),
            json!({
                "enabled": true,
                "acceptAc": true,
                "acceptAcMemberOnly": false,
                "acceptNonAc": false,
                "acceptNonAcMemberOnly": false,
                "rejectOthers": true,
            })
        );
        assert!(
            serde_json::from_value::<QuestRequest>(json!({ "op": "configure", "accept": true }))
                .is_err()
        );
    }
}
