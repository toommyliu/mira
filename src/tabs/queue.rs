use std::{
    path::PathBuf,
    sync::atomic::{AtomicU64, Ordering},
    time::Duration,
};

use super::jobs::ScriptPhase;
use crate::{script_inputs::Values, scripting::Outcome};

#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, serde::Deserialize, serde::Serialize,
)]
pub(crate) struct QueuedJobId(u64);

impl QueuedJobId {
    pub(crate) fn next() -> Self {
        static IDS: AtomicU64 = AtomicU64::new(0);
        Self(IDS.fetch_add(1, Ordering::Relaxed))
    }
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct QueuedJob {
    pub(crate) id: QueuedJobId,
    pub(crate) script: PathBuf,
    pub(crate) values: Option<Values>,
    pub(crate) state: QueueState,
    pub(crate) frozen: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) enum QueueState {
    Waiting,
    Underway(ScriptPhase),
    Ended { outcome: Outcome, took: Duration },
}

impl QueuedJob {
    pub(crate) fn waiting(&self) -> bool {
        matches!(self.state, QueueState::Waiting)
    }

    pub(crate) fn underway(&self) -> bool {
        matches!(self.state, QueueState::Underway(_))
    }
}
