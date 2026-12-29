//! Clipboard time source, replaceable in tests.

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
