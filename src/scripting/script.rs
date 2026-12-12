use std::num::NonZeroU32;

use serde::Deserialize;
use serde_json::Value;

use super::calls::RunId;
use crate::automation::{config::RunConfig, settings::Automation};

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(
    tag = "op",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub(crate) enum Request {
    Beep { times: NonZeroU32 },
    Configure { config: Box<RunConfig> },
}

pub(super) async fn serve(automation: &Automation, run: RunId, request: Request) -> Value {
    match request {
        Request::Beep { times } => crate::beep::beep(times).await,
        Request::Configure { config } => automation.configure_run(run, *config),
    }
    Value::Null
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn script_config_rejects_unknown_fields_and_malformed_registrations() {
        for config in [
            json!({ "enabled": true }),
            json!({ "settings": { "walk": 14 } }),
            json!({ "quests": { "accept": true } }),
            json!({ "boosts": { "acceptRewards": false } }),
            json!({ "drops": { "register": [1] } }),
            json!({ "quests": { "register": [7] } }),
        ] {
            assert!(
                serde_json::from_value::<Request>(json!({
                    "op": "configure", "config": config,
                }))
                .is_err(),
                "{config}"
            );
        }
    }
}
