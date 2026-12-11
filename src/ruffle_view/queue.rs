use std::{
    path::PathBuf,
    sync::atomic::{AtomicU64, Ordering},
    time::{Duration, Instant},
};

use crate::scripting::{Outcome, Values};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(super) struct EntryId(u64);

impl EntryId {
    pub(super) fn next() -> Self {
        static IDS: AtomicU64 = AtomicU64::new(0);
        Self(IDS.fetch_add(1, Ordering::Relaxed))
    }
}

#[derive(Debug, Clone, PartialEq)]
pub(super) struct Entry {
    pub(super) id: EntryId,
    pub(super) script: PathBuf,
    pub(super) values: Option<Values>,
    pub(super) state: State,
}

#[derive(Debug, Clone, PartialEq)]
pub(super) enum State {
    Waiting,
    Running { started: Instant },
    Held,
    Ended { outcome: Outcome, took: Duration },
}

impl Entry {
    pub(super) fn waiting(&self) -> bool {
        matches!(self.state, State::Waiting)
    }

    pub(super) fn underway(&self) -> bool {
        matches!(self.state, State::Running { .. } | State::Held)
    }
}
