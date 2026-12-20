use serde::{Deserialize, Serialize};

use super::watchdog::Rule;
use crate::domain::rooms::Rooms;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub(crate) struct Settings {
    pub(crate) safe_start_stop: bool,
    pub(crate) restart_after_reconnect: bool,
    pub(crate) rooms: Rooms,
    pub(crate) stalled: Rule,
    pub(crate) every: Rule,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            safe_start_stop: true,
            restart_after_reconnect: false,
            rooms: Rooms::default(),
            stalled: Rule::off(15),
            every: Rule::off(120),
        }
    }
}

impl Settings {
    pub(crate) fn normalized(self) -> Self {
        Self {
            stalled: self.stalled.normalized(),
            every: self.every.normalized(),
            ..self
        }
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::automation::watchdog::WatchdogAction;

    #[test]
    fn settings_saved_without_watchdog_rules_load_with_both_rules_off() {
        let saved = json!({ "safeStartStop": false, "restartAfterReconnect": true });
        let settings: Settings = serde_json::from_value(saved).unwrap();
        assert!(!settings.safe_start_stop);
        assert!(settings.restart_after_reconnect);
        assert_eq!(settings.stalled, Rule::off(15));
        assert_eq!(settings.every, Rule::off(120));
    }

    #[test]
    fn watchdog_rules_round_trip_through_their_saved_form() {
        let settings = Settings {
            stalled: Rule {
                action: Some(WatchdogAction::Relogin),
                minutes: 20,
            },
            every: Rule {
                action: Some(WatchdogAction::Restart),
                minutes: 90,
            },
            ..Settings::default()
        };
        let saved = serde_json::to_value(settings).unwrap();
        assert_eq!(
            saved["stalled"],
            json!({ "action": "relogin", "minutes": 20 })
        );
        assert_eq!(
            saved["every"],
            json!({ "action": "restart", "minutes": 90 })
        );
        assert_eq!(serde_json::from_value::<Settings>(saved).unwrap(), settings);
        let off = serde_json::to_value(Settings::default()).unwrap();
        assert_eq!(off["stalled"], json!({ "action": null, "minutes": 15 }));
    }

    #[test]
    fn normalizing_keeps_minutes_between_one_and_a_day() {
        let settings = Settings {
            stalled: Rule::off(0),
            every: Rule::off(5000),
            ..Settings::default()
        }
        .normalized();
        assert_eq!(
            (settings.stalled.minutes, settings.every.minutes),
            (1, 1440)
        );
    }
}
