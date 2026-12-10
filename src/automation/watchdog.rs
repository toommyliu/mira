use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum Action {
    Restart,
    Relogin,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Rule {
    pub(crate) action: Option<Action>,
    pub(crate) minutes: u32,
}

impl Rule {
    pub(crate) const MAX_MINUTES: u32 = 1440;

    pub(crate) const fn off(minutes: u32) -> Self {
        Self {
            action: None,
            minutes,
        }
    }

    pub(crate) fn normalized(self) -> Self {
        Self {
            minutes: self.minutes.clamp(1, Self::MAX_MINUTES),
            ..self
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Trigger {
    Stalled,
    Elapsed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Fired {
    pub(crate) trigger: Trigger,
    pub(crate) action: Action,
    pub(crate) minutes: u32,
}
