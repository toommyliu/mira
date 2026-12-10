use serde::{Deserialize, Deserializer};
use serde_json::json;

use super::calls::Reply;
use crate::{
    automation::{
        auto_relogin,
        game_settings::RenderingMode,
        settings::Automation,
        watchdog::{Action, Rule},
    },
    domain::rooms::Rooms,
};

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(
    tag = "op",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub(crate) enum SettingsRequest {
    Get,
    Update {
        infinite_range: Option<bool>,
        provoke_cell: Option<bool>,
        enemy_magnet: Option<bool>,
        skip_cutscenes: Option<bool>,
        hide_players: Option<bool>,
        rendering: Option<RenderingMode>,
        animations: Option<bool>,
        collisions: Option<bool>,
        ads: Option<bool>,
        #[serde(default, deserialize_with = "rounded")]
        walk_speed: Option<u32>,
        #[serde(default, deserialize_with = "rounded")]
        frame_rate: Option<u32>,
        #[serde(default, deserialize_with = "present")]
        custom_name: Option<Option<String>>,
        #[serde(default, deserialize_with = "present")]
        custom_guild: Option<Option<String>>,
        anti_counter: Option<bool>,
        anti_afk: Option<bool>,
        auto_zone: Option<bool>,
    },
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(
    tag = "op",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub(crate) enum ReloginRequest {
    Get,
    Update {
        enabled: Option<bool>,
        #[serde(default, deserialize_with = "present")]
        server: Option<Option<String>>,
        #[serde(default, deserialize_with = "rounded")]
        delay_seconds: Option<u32>,
        #[serde(default, deserialize_with = "rounded")]
        retries: Option<u32>,
        #[serde(default, deserialize_with = "rounded")]
        backoff_seconds: Option<u32>,
        #[serde(default, deserialize_with = "rounded")]
        backoff_cap_seconds: Option<u32>,
    },
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(
    tag = "op",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub(crate) enum ScriptOptionsRequest {
    Get,
    Update {
        safe_start_stop: Option<bool>,
        restart_after_reconnect: Option<bool>,
        rooms: Option<Rooms>,
        stalled: Option<RulePatch>,
        every: Option<RulePatch>,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct RulePatch {
    #[serde(default, deserialize_with = "present")]
    pub(crate) action: Option<Option<Action>>,
    #[serde(default, deserialize_with = "rounded")]
    pub(crate) minutes: Option<u32>,
}

impl RulePatch {
    fn apply(self, rule: &mut Rule) {
        apply(&mut rule.action, self.action);
        apply(&mut rule.minutes, self.minutes);
    }
}

fn rounded<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Option<u32>, D::Error> {
    Ok(Option::<f64>::deserialize(deserializer)?.map(|number| number.round() as u32))
}

fn present<'de, D: Deserializer<'de>, T: Deserialize<'de>>(
    deserializer: D,
) -> Result<Option<T>, D::Error> {
    T::deserialize(deserializer).map(Some)
}

pub(super) fn serve_relogin(automation: &Automation, request: ReloginRequest) -> Reply {
    let settings = match request {
        ReloginRequest::Get => automation.auto_relogin(),
        ReloginRequest::Update {
            enabled,
            server,
            delay_seconds,
            retries,
            backoff_seconds,
            backoff_cap_seconds,
        } => automation.update_auto_relogin(|settings| {
            apply(&mut settings.enabled, enabled);
            apply(&mut settings.server, server);
            apply(&mut settings.delay_seconds, delay_seconds);
            apply(&mut settings.retries, retries);
            apply(&mut settings.backoff_seconds, backoff_seconds);
            apply(&mut settings.backoff_cap_seconds, backoff_cap_seconds);
        }),
    };
    Ok(relogin(&settings))
}

pub(super) fn serve_script_options(
    automation: &Automation,
    request: ScriptOptionsRequest,
) -> Reply {
    let options = match request {
        ScriptOptionsRequest::Get => automation.scripts(),
        ScriptOptionsRequest::Update {
            safe_start_stop,
            restart_after_reconnect,
            rooms,
            stalled,
            every,
        } => automation.update_scripts(|options| {
            apply(&mut options.safe_start_stop, safe_start_stop);
            apply(
                &mut options.restart_after_reconnect,
                restart_after_reconnect,
            );
            apply(&mut options.rooms, rooms);
            if let Some(stalled) = stalled {
                stalled.apply(&mut options.stalled);
            }
            if let Some(every) = every {
                every.apply(&mut options.every);
            }
        }),
    };
    Ok(json!(options))
}

pub(super) fn serve_settings(automation: &Automation, request: SettingsRequest) -> Reply {
    let (settings, frame_rate) = match request {
        SettingsRequest::Get => (automation.game_settings(), automation.frame_rate()),
        SettingsRequest::Update {
            infinite_range,
            provoke_cell,
            enemy_magnet,
            skip_cutscenes,
            hide_players,
            rendering,
            animations,
            collisions,
            ads,
            walk_speed,
            frame_rate,
            custom_name,
            custom_guild,
            anti_counter,
            anti_afk,
            auto_zone,
        } => {
            let settings = automation.update_game_settings(|settings| {
                apply(&mut settings.infinite_range, infinite_range);
                apply(&mut settings.provoke_cell, provoke_cell);
                apply(&mut settings.enemy_magnet, enemy_magnet);
                apply(&mut settings.skip_cutscenes, skip_cutscenes);
                apply(&mut settings.hide_players, hide_players);
                if let Some(mode) = rendering {
                    settings.rendering.set(mode);
                }
                apply(&mut settings.animations, animations);
                apply(&mut settings.collisions, collisions);
                apply(&mut settings.ads, ads);
                apply(&mut settings.walk_speed, walk_speed);
                apply(&mut settings.custom_name, custom_name);
                apply(&mut settings.custom_guild, custom_guild);
                apply(&mut settings.anti_counter, anti_counter);
                apply(&mut settings.anti_afk, anti_afk);
                apply(&mut settings.auto_zone, auto_zone);
            });
            let frame_rate = match frame_rate {
                Some(fps) => automation.set_frame_rate(fps),
                None => automation.frame_rate(),
            };
            (settings, frame_rate)
        }
    };
    let mut reply = json!(settings);
    reply["frameRate"] = json!(frame_rate);
    Ok(reply)
}

pub(super) fn apply<T>(field: &mut T, value: Option<T>) {
    if let Some(value) = value {
        *field = value;
    }
}

fn relogin(settings: &auto_relogin::Settings) -> serde_json::Value {
    json!({
        "enabled": settings.enabled,
        "server": settings.server,
        "delaySeconds": settings.delay_seconds,
        "retries": settings.retries,
        "backoffSeconds": settings.backoff_seconds,
        "backoffCapSeconds": settings.backoff_cap_seconds,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn relogin_request(value: serde_json::Value) -> ReloginRequest {
        serde_json::from_value(value).unwrap()
    }

    #[test]
    fn an_update_changes_only_the_fields_it_names() {
        let automation = Automation::default();
        automation.update_auto_relogin(|settings| settings.server = Some("Twilly".into()));
        let reply = serve_relogin(
            &automation,
            relogin_request(json!({ "op": "update", "enabled": true, "retries": 5 })),
        );
        assert_eq!(
            reply,
            Ok(json!({
                "enabled": true,
                "server": "Twilly",
                "delaySeconds": 3,
                "retries": 5,
                "backoffSeconds": 5,
                "backoffCapSeconds": 60,
            }))
        );
        assert!(automation.auto_relogin().enabled);
    }

    #[test]
    fn a_null_server_clears_it_and_out_of_range_values_come_back_clamped() {
        let automation = Automation::default();
        automation.update_auto_relogin(|settings| settings.server = Some("Twilly".into()));
        let reply = serve_relogin(
            &automation,
            relogin_request(json!({ "op": "update", "server": null, "delaySeconds": 99999 })),
        )
        .unwrap();
        assert_eq!(reply["server"], json!(null));
        assert_eq!(
            reply["delaySeconds"],
            json!(auto_relogin::Settings::MAX_DELAY_SECONDS)
        );
        assert_eq!(automation.auto_relogin().server, None);
    }

    #[test]
    fn a_settings_update_returns_every_setting_as_stored() {
        let automation = Automation::default();
        let update = serde_json::from_value(json!({
            "op": "update",
            "hidePlayers": true,
            "autoZone": true,
            "antiAfk": true,
            "rendering": "interface-only",
            "walkSpeed": 500,
            "frameRate": 500,
            "customName": "  player1  ",
        }))
        .unwrap();
        assert_eq!(
            serve_settings(&automation, update),
            Ok(json!({
                "infiniteRange": false,
                "provokeCell": false,
                "enemyMagnet": false,
                "skipCutscenes": false,
                "hidePlayers": true,
                "rendering": "interface-only",
                "animations": true,
                "collisions": true,
                "ads": true,
                "walkSpeed": 99,
                "frameRate": 60,
                "customName": "player1",
                "customGuild": null,
                "antiCounter": true,
                "antiAfk": true,
                "autoZone": true,
            }))
        );
        let clear = serde_json::from_value(json!({ "op": "update", "customName": null })).unwrap();
        assert_eq!(
            serve_settings(&automation, clear).unwrap()["customName"],
            json!(null)
        );
        assert!(automation.game_settings().hide_players);
    }

    #[test]
    fn negative_fractional_and_huge_numbers_come_back_rounded_and_clamped() {
        let automation = Automation::default();
        let settings = |value| serve_settings(&automation, serde_json::from_value(value).unwrap());
        let reply =
            settings(json!({ "op": "update", "walkSpeed": -1, "frameRate": 29.6 })).unwrap();
        assert_eq!(
            (&reply["walkSpeed"], &reply["frameRate"]),
            (&json!(1), &json!(30))
        );
        let reply =
            settings(json!({ "op": "update", "walkSpeed": 1e10, "frameRate": -5 })).unwrap();
        assert_eq!(
            (&reply["walkSpeed"], &reply["frameRate"]),
            (&json!(99), &json!(1))
        );
        assert_eq!(
            settings(json!({ "op": "update", "walkSpeed": 12.4 })).unwrap()["walkSpeed"],
            json!(12)
        );

        let reply = serve_relogin(
            &automation,
            relogin_request(json!({
                "op": "update",
                "delaySeconds": -3,
                "retries": 2.5,
                "backoffSeconds": 0.4,
                "backoffCapSeconds": 5e9,
            })),
        )
        .unwrap();
        assert_eq!(reply["delaySeconds"], json!(0));
        assert_eq!(reply["retries"], json!(3));
        assert_eq!(reply["backoffSeconds"], json!(1));
        assert_eq!(reply["backoffCapSeconds"], json!(600));
    }

    #[test]
    fn a_script_options_update_changes_only_the_fields_it_names() {
        let automation = Automation::default();
        let update = serde_json::from_value(json!({
            "op": "update",
            "safeStartStop": false,
            "rooms": { "kind": "private", "room": 4242 },
        }))
        .unwrap();
        assert_eq!(
            serve_script_options(&automation, update),
            Ok(json!({
                "safeStartStop": false,
                "restartAfterReconnect": false,
                "rooms": { "kind": "private", "room": 4242 },
                "stalled": { "action": null, "minutes": 15 },
                "every": { "action": null, "minutes": 120 },
            }))
        );
        let public =
            serde_json::from_value(json!({ "op": "update", "rooms": { "kind": "public" } }))
                .unwrap();
        serve_script_options(&automation, public).unwrap();
        assert_eq!(automation.scripts().rooms, Rooms::Public);
        assert!(!automation.scripts().safe_start_stop);
    }

    #[test]
    fn a_watchdog_rule_update_changes_only_what_it_names_and_clamps_minutes() {
        let automation = Automation::default();
        let update = |patch: serde_json::Value| {
            let mut request = json!({ "op": "update" });
            request
                .as_object_mut()
                .unwrap()
                .extend(patch.as_object().unwrap().clone());
            serve_script_options(&automation, serde_json::from_value(request).unwrap()).unwrap()
        };
        let reply = update(json!({ "stalled": { "action": "relogin" } }));
        assert_eq!(
            reply["stalled"],
            json!({ "action": "relogin", "minutes": 15 })
        );
        assert_eq!(reply["every"], json!({ "action": null, "minutes": 120 }));

        let reply = update(json!({
            "stalled": { "minutes": 29.6 },
            "every": { "action": "restart", "minutes": 5e9 },
        }));
        assert_eq!(
            reply["stalled"],
            json!({ "action": "relogin", "minutes": 30 })
        );
        assert_eq!(
            reply["every"],
            json!({ "action": "restart", "minutes": 1440 })
        );

        let reply = update(json!({ "stalled": { "action": null, "minutes": -4 } }));
        assert_eq!(reply["stalled"], json!({ "action": null, "minutes": 1 }));
        assert_eq!(automation.scripts().stalled, Rule::off(1));
    }

    #[test]
    fn a_watchdog_rule_with_an_unknown_action_or_field_is_rejected() {
        for stalled in [json!({ "action": "reboot" }), json!({ "enabled": true })] {
            assert!(
                serde_json::from_value::<ScriptOptionsRequest>(
                    json!({ "op": "update", "stalled": stalled })
                )
                .is_err()
            );
        }
    }

    #[test]
    fn a_room_outside_the_private_range_is_rejected() {
        for room in [1000, 100_000] {
            assert!(
                serde_json::from_value::<ScriptOptionsRequest>(json!({
                    "op": "update",
                    "rooms": { "kind": "private", "room": room },
                }))
                .is_err()
            );
        }
    }

    #[test]
    fn unknown_fields_are_rejected() {
        assert!(
            serde_json::from_value::<ReloginRequest>(json!({ "op": "update", "delay": 3 }))
                .is_err()
        );
    }
}
