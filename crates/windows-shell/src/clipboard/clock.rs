//! Clipboard time source, replaceable in tests.

use std::sync::{Condvar, MutexGuard};
use std::time::Instant;

/// Reads the current time for clipboard policy and its mailbox wait.
pub(crate) trait Clock {
    fn now(&self) -> Instant;
}

/// The system monotonic clock.
pub(crate) struct SystemClock;

impl Clock for SystemClock {
    fn now(&self) -> Instant {
        Instant::now()
    }
}

/// Waits on `changed` until `ready` holds or the deadline passes.
pub(crate) fn wait_until<'a, T>(
    changed: &Condvar,
    mut state: MutexGuard<'a, T>,
    deadline: Instant,
    now: impl Fn() -> Instant,
    ready: impl Fn(&T) -> bool,
) -> MutexGuard<'a, T> {
    loop {
        if ready(&state) {
            return state;
        }
        let current = now();
        if current >= deadline {
            return state;
        }
        let remaining = deadline.saturating_duration_since(current);
        let (guard, _) = changed
            .wait_timeout(state, remaining)
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        state = guard;
    }
}
