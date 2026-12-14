//! Shared clipboard mailbox between the UI thread, the monitor and the owner.
//!
//! The mailbox coalesces monitor notifications into one pending-change flag,
//! keeps queued writes in FIFO order, carries the stop flag and tracks whether
//! an owner is alive to process work. It is plain std synchronization so host
//! tests can drive it synchronously.

use std::collections::VecDeque;
use std::sync::{Arc, Condvar, Mutex, MutexGuard};

use rappel_core::CapturedContent;

use crate::ClipboardError;

/// Work one mailbox step hands to the clipboard owner.
pub(crate) enum Work {
    /// The mailbox stopped or its owner exited.
    Stop,
    /// The clipboard changed since the last observation.
    Change,
    /// One queued restore, oldest first.
    Write(CapturedContent),
}

/// One shared mailbox, cloned through an [`Arc`].
#[derive(Clone)]
pub(crate) struct Mailbox {
    shared: Arc<Shared>,
}

struct Shared {
    state: Mutex<State>,
    changed: Condvar,
}

#[derive(Default)]
struct State {
    pending_change: bool,
    writes: VecDeque<CapturedContent>,
    stopped: bool,
    owner_alive: bool,
}

impl Mailbox {
    pub(crate) fn new() -> Self {
        Self {
            shared: Arc::new(Shared {
                state: Mutex::new(State::default()),
                changed: Condvar::new(),
            }),
        }
    }

    /// Raises the single pending-change flag; repeated calls coalesce.
    pub(crate) fn request_change(&self) {
        let mut state = self.lock();
        state.pending_change = true;
        self.shared.changed.notify_one();
    }

    /// Queues a write unless the mailbox stopped or has no live owner.
    pub(crate) fn write(&self, content: CapturedContent) -> Result<(), ClipboardError> {
        let mut state = self.lock();
        if state.stopped || !state.owner_alive {
            return Err(ClipboardError::Stopped);
        }
        state.writes.push_back(content);
        self.shared.changed.notify_one();
        Ok(())
    }

    /// Stops the owner; no queued work runs afterwards.
    pub(crate) fn stop(&self) {
        let mut state = self.lock();
        state.stopped = true;
        self.shared.changed.notify_all();
    }

    /// Marks an owner alive until the returned lease is dropped.
    pub(crate) fn acquire_owner(&self) -> OwnerLease {
        let mut state = self.lock();
        state.owner_alive = true;
        OwnerLease {
            shared: Arc::clone(&self.shared),
        }
    }

    /// Blocks until the owner has work or must stop.
    #[cfg(target_os = "windows")]
    pub(crate) fn next(&self) -> Work {
        let mut state = self.lock();
        loop {
            if let Some(work) = take_ready(&mut state) {
                return work;
            }
            state = self
                .shared
                .changed
                .wait(state)
                .unwrap_or_else(|poisoned| poisoned.into_inner());
        }
    }

    /// Non-blocking sibling of the blocking loop for synchronous tests.
    #[cfg(test)]
    pub(crate) fn try_next(&self) -> Option<Work> {
        take_ready(&mut self.lock())
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.shared
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }
}

/// Keeps the mailbox's owner liveness set while the owner runs.
pub(crate) struct OwnerLease {
    shared: Arc<Shared>,
}

impl Drop for OwnerLease {
    fn drop(&mut self) {
        let mut state = self
            .shared
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        state.owner_alive = false;
        self.shared.changed.notify_all();
    }
}

/// Takes the highest-priority ready work, clearing the pending flag as it
/// hands a change to the owner.
fn take_ready(state: &mut State) -> Option<Work> {
    if state.stopped || !state.owner_alive {
        return Some(Work::Stop);
    }
    if state.pending_change {
        state.pending_change = false;
        return Some(Work::Change);
    }
    state.writes.pop_front().map(Work::Write)
}
