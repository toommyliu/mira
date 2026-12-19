use std::{
    path::PathBuf,
    sync::atomic::{AtomicU64, Ordering},
    time::Duration,
};

use super::jobs::ScriptPhase;
use crate::{script_inputs::Values, scripting::Outcome};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) struct EntryId(u64);

impl EntryId {
    pub(crate) fn next() -> Self {
        static IDS: AtomicU64 = AtomicU64::new(0);
        Self(IDS.fetch_add(1, Ordering::Relaxed))
    }
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Entry {
    pub(crate) id: EntryId,
    pub(crate) script: PathBuf,
    pub(crate) values: Option<Values>,
    pub(crate) state: State,
    pub(crate) frozen: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) enum State {
    Waiting,
    Underway(ScriptPhase),
    Ended { outcome: Outcome, took: Duration },
}

impl Entry {
    pub(crate) fn waiting(&self) -> bool {
        matches!(self.state, State::Waiting)
    }

    pub(crate) fn underway(&self) -> bool {
        matches!(self.state, State::Underway(_))
    }
}
