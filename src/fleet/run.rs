use std::path::Path;

use gpui::App;
use serde::{Deserialize, Serialize};

use crate::{
    accounts::{Account, AccountId},
    script_inputs::Values,
    tabs::{access::Accepted, presence::Presence, queue::QueuedJobId, setup::Work},
};

#[derive(Clone)]
pub(crate) struct RunConflict {
    pub(crate) account: AccountId,
    pub(crate) name: String,
    pub(crate) work: Work,
}

#[derive(Clone, Copy, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum Same {
    #[default]
    Leave,
    Restart,
}

impl RunConflict {
    pub(crate) fn same(&self, other: &Self) -> bool {
        self.account == other.account && self.work.same(&other.work)
    }
}

pub(crate) enum RunPlan {
    Leave,
    LogIn,
    Start(Option<Box<RunConflict>>),
}

impl RunPlan {
    pub(crate) fn of(
        account: &Account,
        presence: &Presence,
        script: &Path,
        values: Option<&Values>,
        same: Same,
        accepted: Accepted,
        cx: &App,
    ) -> Self {
        if presence.broken() {
            return Self::Leave;
        }
        let id = account.id();
        let live = presence.live();
        let unstarted = live.is_some_and(|live| live.asking() && !live.script.live);
        let kept = !unstarted && presence.busy_with() == Some(script);
        let other_inputs = live
            .and_then(|live| live.script.effective_inputs.as_deref())
            .zip(values)
            .is_some_and(|(live, requested)| live != requested);
        if kept && !other_inputs {
            let starts_over = same == Same::Restart && presence.mid_run();
            if presence.signed_out() && !starts_over {
                return Self::LogIn;
            }
            if same == Same::Leave {
                return Self::Leave;
            }
        }
        let Some(work) = Work::of(&id, presence, accepted, cx) else {
            return Self::Start(None);
        };
        Self::Start(Some(Box::new(RunConflict {
            account: id,
            name: account.display_name().to_owned(),
            work,
        })))
    }

    pub(crate) fn effect(&self, presence: &Presence) -> RunEffect {
        match self {
            Self::Leave => RunEffect::Stays,
            Self::LogIn => RunEffect::LogsIn,
            Self::Start(conflict) => RunEffect::start(presence, conflict.is_some()),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum RunEffect {
    Starts,
    Opens,
    LogsIn,
    Stops,
    Clears,
    Stays,
}

impl RunEffect {
    pub(crate) fn for_account(presence: &Presence) -> Self {
        Self::start(presence, presence.has_work())
    }

    fn start(presence: &Presence, replaces: bool) -> Self {
        if replaces && presence.busy_with().is_some() {
            Self::Stops
        } else if replaces {
            Self::Clears
        } else if !presence.opened() {
            Self::Opens
        } else if presence.signed_out() {
            Self::LogsIn
        } else {
            Self::Starts
        }
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct RunTarget {
    pub(crate) account_id: AccountId,
    pub(crate) accounts_revision: u64,
    pub(crate) inputs_revision: u64,
    pub(crate) tab_id: Option<u64>,
    pub(crate) revision: Option<u64>,
    pub(crate) launch_job: Option<QueuedJobId>,
    pub(crate) same: Same,
    pub(crate) effect: RunEffect,
}
