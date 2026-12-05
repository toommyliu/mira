use std::collections::VecDeque;

use super::{LogCursor, script::failure};
use crate::scripting::Outcome;

const KEPT: usize = 32;

#[derive(Clone, Debug, PartialEq)]
pub(crate) enum RunEnd {
    Finished,
    Stopped,
    Failed(String),
}

impl RunEnd {
    pub(super) fn of(outcome: &Outcome) -> Self {
        match outcome {
            Outcome::Completed | Outcome::Exited { .. } => Self::Finished,
            Outcome::Stopped => Self::Stopped,
            Outcome::Failed { .. } | Outcome::Killed(_) => {
                Self::Failed(failure(outcome).unwrap_or_default())
            }
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct RunRecord {
    pub(crate) from: LogCursor,
    pub(crate) ended: Option<(LogCursor, RunEnd)>,
}

#[derive(Default)]
pub(super) struct RunHistory {
    last: u64,
    kept: VecDeque<(u64, RunRecord)>,
}

impl RunHistory {
    pub(super) fn open(&mut self, from: LogCursor) -> u64 {
        self.last += 1;
        if self.kept.len() == KEPT {
            self.kept.pop_front();
        }
        self.kept
            .push_back((self.last, RunRecord { from, ended: None }));
        self.last
    }

    pub(super) fn get(&self, run: u64) -> Option<&RunRecord> {
        self.kept
            .iter()
            .find_map(|(id, record)| (*id == run).then_some(record))
    }

    pub(super) fn close(&mut self, run: u64, to: LogCursor, end: RunEnd) {
        if let Some((_, record)) = self.kept.iter_mut().find(|(id, _)| *id == run)
            && record.ended.is_none()
        {
            record.ended = Some((to, end));
        }
    }

    pub(super) fn any_open(&self) -> bool {
        self.kept.iter().any(|(_, record)| record.ended.is_none())
    }

    pub(super) fn stop_all_but(&mut self, alive: [Option<u64>; 2], to: LogCursor) -> bool {
        let mut stopped = false;
        for (id, record) in &mut self.kept {
            if record.ended.is_none() && !alive.contains(&Some(*id)) {
                record.ended = Some((to, RunEnd::Stopped));
                stopped = true;
            }
        }
        stopped
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_tab_keeps_how_its_last_32_runs_ended() {
        let mut history = RunHistory::default();
        let first = history.open(LogCursor::default());
        let second = history.open(LogCursor::default());
        history.close(first, LogCursor::default(), RunEnd::Failed("boom".into()));
        history.close(first, LogCursor::default(), RunEnd::Finished);

        assert_eq!(
            history.get(first).unwrap().ended,
            Some((LogCursor::default(), RunEnd::Failed("boom".into())))
        );
        assert!(history.any_open());
        assert!(!history.stop_all_but([Some(second), None], LogCursor::default()));
        assert!(history.stop_all_but([None, None], LogCursor::default()));
        assert_eq!(
            history.get(second).unwrap().ended,
            Some((LogCursor::default(), RunEnd::Stopped))
        );

        let latest = (0..KEPT)
            .map(|_| history.open(LogCursor::default()))
            .last()
            .unwrap();
        assert_eq!(history.get(first), None);
        assert!(history.get(latest).is_some());
    }
}
