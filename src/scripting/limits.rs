use std::{
    cell::{Cell, RefCell},
    collections::HashSet,
    ptr,
    rc::Rc,
    sync::{
        Arc, OnceLock,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

use rquickjs::{
    allocator::{Allocator, RustAllocator},
    runtime::InterruptHandler,
};

use super::calls::CallId;
use crate::domain::auth::SWITCH_TIMEOUT;

#[derive(Debug, Clone, Copy)]
pub(crate) struct Limits {
    pub(crate) turn: Duration,
    pub(crate) memory: usize,
    pub(crate) stack: usize,
    pub(crate) stop_grace: Duration,
    pub(crate) logout_grace: Duration,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            turn: Duration::from_secs(5),
            memory: 64 << 20,
            stack: 1 << 20,
            stop_grace: Duration::from_secs(5),
            logout_grace: Duration::from_secs(15),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Tripped {
    Stop,
    Turn,
    Cleanup,
    Logout,
}

const BUSY_AT_STOP: Duration = Duration::from_millis(50);

#[derive(Default)]
pub(super) struct Clock {
    requested: OnceLock<Instant>,
    stop: AtomicBool,
    finished: AtomicBool,
}

impl Clock {
    pub(super) fn new() -> Arc<Self> {
        Arc::default()
    }

    pub(super) fn request_stop(&self) {
        self.requested.get_or_init(Instant::now);
    }

    pub(super) fn graceful_stop_requested(&self) -> bool {
        self.requested.get().is_some()
    }

    pub(super) fn stop_requested(&self) -> bool {
        self.graceful_stop_requested() || self.stopped_now()
    }

    pub(super) fn stop_now(&self) {
        self.stop.store(true, Ordering::SeqCst);
    }

    pub(super) fn stopped_now(&self) -> bool {
        self.stop.load(Ordering::SeqCst)
    }

    pub(super) fn finish(&self) {
        self.finished.store(true, Ordering::SeqCst);
    }

    pub(super) fn cut_short(&self) -> bool {
        self.stopped_now() && !self.finished.load(Ordering::SeqCst)
    }
}

#[derive(Clone, Copy)]
pub(super) struct ExitRequest {
    pub(super) logout: bool,
    pub(super) close_tab: bool,
}

#[derive(Clone, Copy)]
enum ExitPhase {
    Cleanup(Instant),
    Logout(Instant),
}

enum FollowStops {
    Pending(HashSet<CallId>),
    Finished(Instant),
}

pub(super) struct Deadlines {
    clock: Arc<Clock>,
    limits: Limits,
    turn_started: Cell<Option<Instant>>,
    exit: Cell<Option<(ExitRequest, ExitPhase)>>,
    follow: RefCell<FollowStops>,
    tripped: Cell<Option<Tripped>>,
}

impl Deadlines {
    pub(super) fn new(clock: Arc<Clock>, limits: Limits) -> Rc<Self> {
        Rc::new(Self {
            clock,
            limits,
            turn_started: Cell::new(None),
            exit: Cell::new(None),
            follow: RefCell::new(FollowStops::Pending(HashSet::new())),
            tripped: Cell::new(None),
        })
    }

    pub(super) fn turn<T>(&self, run: impl FnOnce() -> T) -> T {
        self.turn_started.set(Some(Instant::now()));
        let result = run();
        self.turn_started.set(None);
        result
    }

    pub(super) fn exiting(&self) -> bool {
        self.exit.get().is_some()
    }

    pub(super) fn exit_request(&self) -> Option<ExitRequest> {
        self.exit.get().map(|(request, _)| request)
    }

    pub(super) fn begin_exit(&self, request: ExitRequest) -> bool {
        if self.exiting() || self.clock.stop_requested() {
            return false;
        }
        let phase = ExitPhase::Cleanup(Instant::now());
        self.exit.set(Some((request, phase)));
        true
    }

    pub(super) fn begin_logout(&self) -> bool {
        let Some((request, ExitPhase::Cleanup(_))) = self.exit.get() else {
            return false;
        };
        if self.tripped().is_some() {
            return false;
        }
        let phase = ExitPhase::Logout(Instant::now());
        self.exit.set(Some((request, phase)));
        true
    }

    pub(super) fn stopping_follow(&self, id: CallId) {
        if self.tripped().is_none()
            && let FollowStops::Pending(ids) = &mut *self.follow.borrow_mut()
        {
            ids.insert(id);
        }
    }

    pub(super) fn replied(&self, id: CallId, stopping: bool) {
        let mut follow = self.follow.borrow_mut();
        if let FollowStops::Pending(ids) = &mut *follow
            && ids.remove(&id)
            && ids.is_empty()
            && (self.exiting() || stopping)
        {
            *follow = FollowStops::Finished(Instant::now());
        }
    }

    fn deadline(&self) -> Option<(Instant, Tripped)> {
        let phase = self.exit.get().map(|(_, phase)| phase);
        let (start, reason) = match phase {
            Some(ExitPhase::Logout(start)) => {
                return Some((start + self.limits.logout_grace, Tripped::Logout));
            }
            Some(ExitPhase::Cleanup(start)) => (start, Tripped::Cleanup),
            None => (*self.clock.requested.get()?, Tripped::Stop),
        };
        // Follow.stop waits for the current move, which can include logging back in.
        let start = match &*self.follow.borrow() {
            FollowStops::Pending(ids) if ids.is_empty() => start,
            FollowStops::Pending(_) => start + SWITCH_TIMEOUT,
            FollowStops::Finished(at) => *at,
        };
        Some((start + self.limits.stop_grace, reason))
    }

    pub(super) fn remaining(&self) -> Option<Duration> {
        self.deadline()
            .map(|(end, _)| end.saturating_duration_since(Instant::now()))
    }

    pub(super) fn finish(&self) {
        self.clock.finish();
    }

    pub(super) fn ended_before_shutdown(&self) -> bool {
        self.clock.stopped_now() && self.tripped.get().is_none()
    }

    pub(super) fn tripped(&self) -> Option<Tripped> {
        self.tripped.get().or_else(|| {
            if self.clock.stopped_now() {
                return Some(Tripped::Stop);
            }
            let (end, reason) = self.deadline()?;
            (Instant::now() >= end).then_some(reason)
        })
    }

    pub(super) fn interrupt_handler(self: &Rc<Self>) -> InterruptHandler {
        let deadlines = self.clone();
        Box::new(move || {
            let tripped = deadlines.tripped().or_else(|| {
                let started = deadlines.turn_started.get()?;
                if !deadlines.exiting()
                    && let Some(&requested) = deadlines.clock.requested.get()
                    && started < requested
                    && requested.elapsed() >= BUSY_AT_STOP
                {
                    return Some(Tripped::Stop);
                }
                (started.elapsed() >= deadlines.limits.turn).then_some(Tripped::Turn)
            });
            deadlines.tripped.set(tripped);
            tripped.is_some()
        })
    }
}

pub(super) struct CappedAllocator {
    limit: usize,
    used: usize,
}

impl CappedAllocator {
    pub(super) fn new(limit: usize) -> Self {
        Self { limit, used: 0 }
    }

    fn admit(&self, size: usize) -> bool {
        self.used.saturating_add(size) <= self.limit
    }
}

// SAFETY: every allocation is made and released by RustAllocator; this type only tracks sizes.
unsafe impl Allocator for CappedAllocator {
    fn alloc(&mut self, size: usize) -> *mut u8 {
        if !self.admit(size) {
            return ptr::null_mut();
        }
        let allocated = RustAllocator.alloc(size);
        if !allocated.is_null() {
            self.used += unsafe { RustAllocator::usable_size(allocated) };
        }
        allocated
    }

    fn calloc(&mut self, count: usize, size: usize) -> *mut u8 {
        let Some(total) = count.checked_mul(size) else {
            return ptr::null_mut();
        };
        if !self.admit(total) {
            return ptr::null_mut();
        }
        let allocated = RustAllocator.calloc(count, size);
        if !allocated.is_null() {
            self.used += unsafe { RustAllocator::usable_size(allocated) };
        }
        allocated
    }

    unsafe fn dealloc(&mut self, allocated: *mut u8) {
        unsafe {
            self.used -= RustAllocator::usable_size(allocated);
            RustAllocator.dealloc(allocated);
        }
    }

    unsafe fn realloc(&mut self, allocated: *mut u8, new_size: usize) -> *mut u8 {
        if allocated.is_null() {
            return self.alloc(new_size);
        }
        let old_size = unsafe { RustAllocator::usable_size(allocated) };
        if new_size > old_size && !self.admit(new_size - old_size) {
            return ptr::null_mut();
        }
        let moved = unsafe { RustAllocator.realloc(allocated, new_size) };
        if !moved.is_null() {
            self.used = self.used - old_size + unsafe { RustAllocator::usable_size(moved) };
        }
        moved
    }

    unsafe fn usable_size(allocated: *mut u8) -> usize {
        unsafe { RustAllocator::usable_size(allocated) }
    }
}
