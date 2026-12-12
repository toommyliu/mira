use std::{
    cell::Cell,
    rc::{Rc, Weak},
    sync::atomic::{AtomicU64, Ordering},
    time::Instant,
};

use super::queue::EntryId;

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Progress {
    Opening,
    Waiting(EntryId),
    Held(EntryId),
    Running(EntryId),
    Joined(EntryId),
    Failed,
    Finished(Instant),
    Paused(EntryId),
    Inactive,
}

#[derive(Debug)]
struct Request {
    progress: Cell<Progress>,
    attempt: Cell<u64>,
    revision: Cell<u64>,
}

fn next_revision() -> u64 {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    NEXT.fetch_add(1, Ordering::Relaxed)
}

#[derive(Debug)]
pub(super) struct Claim(Weak<Request>, pub(super) Option<uuid::Uuid>);

#[derive(Clone, Debug)]
pub(super) struct Target {
    request: Weak<Request>,
    attempt: u64,
}

pub(super) struct Receipt(Rc<Request>);

impl Receipt {
    pub(super) fn at(progress: Progress) -> Self {
        Self(Rc::new(Request {
            progress: Cell::new(progress),
            attempt: Cell::new(0),
            revision: Cell::new(next_revision()),
        }))
    }

    #[cfg(test)]
    pub(super) fn new() -> (Self, Rc<Claim>) {
        Self::with_preset(None)
    }

    pub(super) fn with_preset(preset: Option<uuid::Uuid>) -> (Self, Rc<Claim>) {
        let receipt = Self::at(Progress::Opening);
        let claim = Rc::new(Claim(Rc::downgrade(&receipt.0), preset));
        (receipt, claim)
    }

    pub(super) fn progress(&self) -> Progress {
        self.0.progress.get()
    }

    pub(super) fn revision(&self) -> u64 {
        self.0.revision.get()
    }

    pub(super) fn queued(&self) -> Option<EntryId> {
        match self.progress() {
            Progress::Waiting(id) | Progress::Paused(id) => Some(id),
            _ => None,
        }
    }

    pub(super) fn target(&self) -> Target {
        Target {
            request: Rc::downgrade(&self.0),
            attempt: self.0.attempt.get(),
        }
    }
}

impl Target {
    pub(super) fn cancel(&self) -> Option<EntryId> {
        let request = self.request.upgrade()?;
        if request.attempt.get() != self.attempt {
            return None;
        }
        let entry = match request.progress.get() {
            Progress::Opening => None,
            Progress::Waiting(id)
            | Progress::Held(id)
            | Progress::Running(id)
            | Progress::Joined(id) => Some(id),
            Progress::Failed | Progress::Finished(_) | Progress::Paused(_) | Progress::Inactive => {
                return None;
            }
        };
        request.progress.set(Progress::Inactive);
        entry
    }
}

impl Claim {
    pub(super) fn wanted(&self) -> bool {
        self.0
            .upgrade()
            .is_some_and(|request| request.progress.get() != Progress::Inactive)
    }

    pub(super) fn update(&self, progress: Progress) {
        if let Some(request) = self.0.upgrade()
            && request.progress.get() != Progress::Inactive
        {
            let previous = request.progress.replace(progress);
            if matches!(previous, Progress::Failed | Progress::Paused(_))
                && matches!(
                    progress,
                    Progress::Running(_)
                        | Progress::Waiting(_)
                        | Progress::Held(_)
                        | Progress::Joined(_)
                )
            {
                request.attempt.set(request.attempt.get() + 1);
                request.revision.set(next_revision());
            } else if matches!(progress, Progress::Joined(_))
                && !matches!(previous, Progress::Joined(_))
            {
                // Manager retains the original target. The dashboard rebuilds its targets at Stop.
                request.revision.set(next_revision());
            }
        }
    }
}

impl PartialEq for Claim {
    fn eq(&self, other: &Self) -> bool {
        self.0.ptr_eq(&other.0)
    }
}

impl Drop for Claim {
    fn drop(&mut self) {
        if let Some(request) = self.0.upgrade()
            && !matches!(request.progress.get(), Progress::Finished(_))
        {
            request.progress.set(Progress::Inactive);
        }
    }
}
