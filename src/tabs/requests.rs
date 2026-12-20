use std::{
    cell::Cell,
    rc::{Rc, Weak},
    sync::atomic::{AtomicU64, Ordering},
    time::Instant,
};

use super::queue::QueuedJobId;

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum MemberProgress {
    Opening,
    Waiting(QueuedJobId),
    Held(QueuedJobId),
    Running(QueuedJobId),
    Joined(QueuedJobId),
    Failed,
    Finished(Instant),
    Paused(QueuedJobId),
    Inactive,
}

#[derive(Debug)]
struct MemberRequest {
    progress: Cell<MemberProgress>,
    attempt: Cell<u64>,
    revision: Cell<u64>,
}

fn next_revision() -> u64 {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    NEXT.fetch_add(1, Ordering::Relaxed)
}

#[derive(Debug)]
pub(crate) struct JobClaim(Weak<MemberRequest>, pub(super) Option<uuid::Uuid>);

#[derive(Clone, Debug)]
pub(crate) struct CancelTarget {
    request: Weak<MemberRequest>,
    attempt: u64,
}

pub(crate) struct ProgressHandle(Rc<MemberRequest>);

impl ProgressHandle {
    pub(crate) fn at(progress: MemberProgress) -> Self {
        Self(Rc::new(MemberRequest {
            progress: Cell::new(progress),
            attempt: Cell::new(0),
            revision: Cell::new(next_revision()),
        }))
    }

    #[cfg(test)]
    pub(super) fn new() -> (Self, Rc<JobClaim>) {
        Self::with_preset(None)
    }

    pub(crate) fn with_preset(preset: Option<uuid::Uuid>) -> (Self, Rc<JobClaim>) {
        let handle = Self::at(MemberProgress::Opening);
        let claim = Rc::new(JobClaim(Rc::downgrade(&handle.0), preset));
        (handle, claim)
    }

    pub(crate) fn progress(&self) -> MemberProgress {
        self.0.progress.get()
    }

    pub(crate) fn revision(&self) -> u64 {
        self.0.revision.get()
    }

    pub(crate) fn queued(&self) -> Option<QueuedJobId> {
        match self.progress() {
            MemberProgress::Waiting(id) | MemberProgress::Paused(id) => Some(id),
            _ => None,
        }
    }

    pub(crate) fn target(&self) -> CancelTarget {
        CancelTarget {
            request: Rc::downgrade(&self.0),
            attempt: self.0.attempt.get(),
        }
    }
}

impl CancelTarget {
    pub(crate) fn cancel(&self) -> Option<QueuedJobId> {
        let request = self.request.upgrade()?;
        if request.attempt.get() != self.attempt {
            return None;
        }
        let entry = match request.progress.get() {
            MemberProgress::Opening => None,
            MemberProgress::Waiting(id)
            | MemberProgress::Held(id)
            | MemberProgress::Running(id)
            | MemberProgress::Joined(id) => Some(id),
            MemberProgress::Failed
            | MemberProgress::Finished(_)
            | MemberProgress::Paused(_)
            | MemberProgress::Inactive => {
                return None;
            }
        };
        request.progress.set(MemberProgress::Inactive);
        entry
    }
}

impl JobClaim {
    pub(crate) fn wanted(&self) -> bool {
        self.0
            .upgrade()
            .is_some_and(|request| request.progress.get() != MemberProgress::Inactive)
    }

    pub(crate) fn update(&self, progress: MemberProgress) {
        if let Some(request) = self.0.upgrade()
            && request.progress.get() != MemberProgress::Inactive
        {
            let previous = request.progress.replace(progress);
            // Manager retains the original target. The dashboard rebuilds its targets at Stop.
            if matches!(previous, MemberProgress::Failed | MemberProgress::Paused(_))
                && matches!(
                    progress,
                    MemberProgress::Running(_)
                        | MemberProgress::Waiting(_)
                        | MemberProgress::Held(_)
                        | MemberProgress::Joined(_)
                )
            {
                request.attempt.set(request.attempt.get() + 1);
                request.revision.set(next_revision());
            } else if matches!(progress, MemberProgress::Joined(_))
                && !matches!(previous, MemberProgress::Joined(_))
            {
                request.revision.set(next_revision());
            }
        }
    }
}

impl PartialEq for JobClaim {
    fn eq(&self, other: &Self) -> bool {
        self.0.ptr_eq(&other.0)
    }
}

impl Drop for JobClaim {
    fn drop(&mut self) {
        if let Some(request) = self.0.upgrade()
            && !matches!(request.progress.get(), MemberProgress::Finished(_))
        {
            request.progress.set(MemberProgress::Inactive);
        }
    }
}
