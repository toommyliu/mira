use serde::{Deserialize, Serialize};

use super::calls::CallResult;
use crate::{
    automation::{
        auto_relogin,
        config::{SettingsPatch, apply, present, rounded},
        game_settings, scripts,
        settings::Automation,
        watchdog::{Rule, WatchdogAction},
    },
    domain::{arguments::Name, rooms::Rooms},
    ids::RunId,
};

#[derive(Clone, Copy)]
pub(super) enum EditScope {
    ByRequest(RunId),
    Run(RunId),
}

impl EditScope {
    pub(super) fn owner(self, temporary: bool) -> Option<RunId> {
        match self {
            Self::ByRequest(run) => temporary.then_some(run),
            Self::Run(run) => Some(run),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Change<P> {
    #[serde(default)]
    pub(super) temporary: bool,
    #[serde(flatten)]
    pub(super) patch: P,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(
    tag = "op",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub(crate) enum SettingsRequest {
    Get,
    Update(Change<SettingsPatch>),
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
        server: Option<Option<Name>>,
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
    pub(crate) action: Option<Option<WatchdogAction>>,
    #[serde(default, deserialize_with = "rounded")]
    pub(crate) minutes: Option<u32>,
}

impl RulePatch {
    fn apply(self, rule: &mut Rule) {
        apply(&mut rule.action, self.action);
        apply(&mut rule.minutes, self.minutes);
    }
}

pub(super) fn serve_relogin(
    automation: &Automation,
    run: Option<RunId>,
    request: ReloginRequest,
) -> CallResult {
    let mut settings = match request {
        ReloginRequest::Get => automation.auto_relogin(),
        ReloginRequest::Update {
            enabled,
            server,
            delay_seconds,
            retries,
            backoff_seconds,
            backoff_cap_seconds,
        } => automation.edit_auto_relogin(run, |settings| {
            apply(&mut settings.enabled, enabled);
            apply(
                &mut settings.server,
                server.map(|server| server.map(Into::into)),
            );
            apply(&mut settings.delay_seconds, delay_seconds);
            apply(&mut settings.retries, retries);
            apply(&mut settings.backoff_seconds, backoff_seconds);
            apply(&mut settings.backoff_cap_seconds, backoff_cap_seconds);
        }),
    };
    Ok(reply!(
        AutoReloginSettings,
        AutoReloginSettings {
            enabled: settings.enabled,
            server: settings.server.take(),
            settings,
        }
    ))
}

pub(super) fn serve_script_options(
    automation: &Automation,
    request: ScriptOptionsRequest,
) -> CallResult {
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
    Ok(reply!(scripts::Settings, options))
}

pub(super) fn serve_settings(
    automation: &Automation,
    scope: EditScope,
    request: SettingsRequest,
) -> CallResult {
    if let SettingsRequest::Update(Change { patch, temporary }) = request {
        if let Some(run) = scope.owner(temporary) {
            automation.update_game_settings_for_run(run, patch);
        } else {
            let frame_rate = patch.frame_rate;
            automation.update_game_settings(|settings| patch.apply(settings));
            if let Some(fps) = frame_rate {
                automation.set_frame_rate(fps);
            }
        }
    }
    let settings = automation.game_settings();
    Ok(reply!(
        GameSettings,
        GameSettings {
            frame_rate: automation.effective_frame_rate(&settings),
            settings,
        }
    ))
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct GameSettings {
    #[serde(flatten)]
    settings: game_settings::Settings,
    frame_rate: Option<u32>,
}

#[derive(Serialize)]
struct AutoReloginSettings {
    enabled: bool,
    server: Option<String>,
    #[serde(flatten)]
    settings: auto_relogin::Settings,
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    const RUN: RunId = RunId(1);
    const SCOPE: EditScope = EditScope::ByRequest(RUN);

    fn relogin_request(value: serde_json::Value) -> ReloginRequest {
        serde_json::from_value(value).unwrap()
    }

    #[test]
    fn replacing_a_run_keeps_explicit_relogin_edits_and_ignores_late_cleanup() {
        let tab = Automation::default();
        let update = |run, value| serve_relogin(&tab, run, relogin_request(value)).unwrap();
        let first = RunId(1);
        let second = RunId(2);
        update(
            Some(first),
            json!({ "op": "update", "enabled": true, "server": "Twilly" }),
        );
        update(None, json!({ "op": "update", "enabled": true }));
        let live = update(Some(second), json!({ "op": "update", "retries": 5 }));
        assert_eq!(live["server"], json!(null));
        tab.end_run(first);
        assert_eq!(tab.auto_relogin().retries, 5);
        tab.end_run(second);
        assert!(tab.auto_relogin().enabled);
        assert_eq!(tab.auto_relogin().retries, 3);
    }

    #[test]
    fn an_update_changes_only_the_fields_it_names() {
        let automation = Automation::default();
        automation.update_auto_relogin(|settings| settings.server = Some("Twilly".into()));
        let reply = serve_relogin(
            &automation,
            None,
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
            None,
            relogin_request(json!({ "op": "update", "server": null, "delaySeconds": 99999 })),
        )
        .unwrap();
        assert_eq!(reply["server"], json!(null));
        assert_eq!(
            reply["delaySeconds"],
            json!(auto_relogin::Settings::DELAY_SECONDS.1)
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
            serve_settings(&automation, SCOPE, update),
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
            serve_settings(&automation, SCOPE, clear).unwrap()["customName"],
            json!(null)
        );
        assert!(automation.game_settings().hide_players);
    }

    #[test]
    fn updating_settings_returns_live_values_but_only_keeps_the_fields_given() {
        let tab = Automation::default();
        let temporary = serde_json::from_value(json!({
            "op": "update", "temporary": true, "hidePlayers": true, "walkSpeed": 12, "antiCounter": false
        }))
        .unwrap();
        let reply = serve_settings(&tab, SCOPE, temporary).unwrap();
        assert_eq!(reply["antiCounter"], false);
        assert_eq!(reply["hidePlayers"], true);
        assert_eq!(reply["walkSpeed"], 12);
        let update = serde_json::from_value(json!({ "op": "update", "walkSpeed": 20 })).unwrap();
        let reply = serve_settings(&tab, SCOPE, update).unwrap();
        assert_eq!(reply["hidePlayers"], true);
        assert_eq!(reply["walkSpeed"], 20);

        tab.end_run(RUN);
        let reply = serve_settings(&tab, SCOPE, SettingsRequest::Get).unwrap();
        assert_eq!(reply["antiCounter"], true);
        assert_eq!(reply["hidePlayers"], false);
        assert_eq!(reply["walkSpeed"], 20);
    }

    #[test]
    fn restoring_settings_saved_before_load_keeps_the_current_frame_rate() {
        let tab = Automation::default();
        let settings =
            |value| serve_settings(&tab, SCOPE, serde_json::from_value(value).unwrap()).unwrap();
        let mut saved = settings(json!({ "op": "get" }));
        assert_eq!(saved.get("frameRate"), Some(&json!(null)));

        settings(json!({ "op": "update", "frameRate": 30, "hidePlayers": true }));
        saved["op"] = json!("update");
        settings(saved);
        let restored = settings(json!({ "op": "get" }));
        assert_eq!(restored["frameRate"], 30);
        assert_eq!(restored["hidePlayers"], false);
    }

    #[test]
    fn temporary_minimal_rendering_immediately_limits_the_observed_frame_rate() {
        let tab = Automation::default();
        tab.set_online(true);
        tab.observe_frame_rate(24.0);
        let settings =
            |value| serve_settings(&tab, SCOPE, serde_json::from_value(value).unwrap()).unwrap();
        let reply = settings(json!({ "op": "update", "rendering": "minimal", "temporary": true }));
        assert_eq!(reply["frameRate"], 2);
        assert_eq!(settings(json!({ "op": "get" }))["frameRate"], 2);
        tab.end_run(RUN);
        assert_eq!(settings(json!({ "op": "get" }))["frameRate"], 24);
    }

    #[test]
    fn temporary_frame_rates_return_the_effective_rate_without_saving_it() {
        let tab = Automation::default();
        tab.set_online(true);
        tab.observe_frame_rate(24.0);
        let settings =
            |value| serve_settings(&tab, SCOPE, serde_json::from_value(value).unwrap()).unwrap();
        let reply = settings(json!({ "op": "update", "frameRate": 47.8, "temporary": true }));
        assert_eq!(reply["frameRate"], 48);
        tab.set_unfocused(true);
        assert_eq!(settings(json!({ "op": "get" }))["frameRate"], 8);
        let reply = settings(json!({ "op": "update", "rendering": "minimal", "temporary": true }));
        assert_eq!(reply["frameRate"], 2);
        assert_eq!(*tab.watch_frame_rate_requests().borrow(), None);
        tab.end_run(RUN);
        tab.set_unfocused(false);
        assert_eq!(settings(json!({ "op": "get" }))["frameRate"], 24);
    }

    #[test]
    fn negative_fractional_and_huge_numbers_come_back_rounded_and_clamped() {
        let automation = Automation::default();
        let settings =
            |value| serve_settings(&automation, SCOPE, serde_json::from_value(value).unwrap());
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
            None,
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
}
