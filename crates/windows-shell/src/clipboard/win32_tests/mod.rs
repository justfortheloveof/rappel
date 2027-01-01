//! End-to-end tests against the real Windows clipboard.
//!
//! These tests require an interactive Windows desktop with a working clipboard
//! and monitor. They run serially through a process-wide lock held by each test
//! harness and replace the current clipboard content without saving or
//! restoring it. Waits are bounded, and cleanup runs on both success and
//! unwind.

use std::sync::{Mutex, MutexGuard};
use std::time::Duration;

mod capture_restore;
mod fixture;
mod harness;

/// Bound for waits on a start, capture or restore event.
pub(super) const EVENT_DEADLINE: Duration = Duration::from_secs(5);
/// Bound for checking the default shutdown limit.
#[allow(dead_code)]
pub(super) const SHUTDOWN_DEADLINE: Duration = Duration::from_secs(3);
/// Quiet window for asserting that no extra event arrives.
#[allow(dead_code)]
pub(super) const QUIET_PERIOD: Duration = Duration::from_millis(250);

static SUITE_LOCK: Mutex<()> = Mutex::new(());

/// Holds the process-wide clipboard lock until it drops.
struct SuiteGuard {
    _guard: MutexGuard<'static, ()>,
}

/// Takes the process-wide clipboard lock for the rest of the test.
fn lock_suite() -> SuiteGuard {
    SuiteGuard {
        _guard: SUITE_LOCK
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()),
    }
}

/// Shared failure context for a bounded wait timeout.
struct TimeoutReport<'a> {
    row: &'a str,
    condition: &'a str,
    elapsed: Duration,
    deadline: Duration,
    clipboard: &'a str,
    pending_captures: usize,
    pending_outcomes: usize,
    wakes: u64,
}

impl TimeoutReport<'_> {
    fn message(&self) -> String {
        format!(
            "{}: timed out after {:.3}s waiting for {} (deadline {:.3}s); clipboard: {}; pending captures: {}, pending outcomes: {}, wakes: {}",
            self.row,
            self.elapsed.as_secs_f64(),
            self.condition,
            self.deadline.as_secs_f64(),
            self.clipboard,
            self.pending_captures,
            self.pending_outcomes,
            self.wakes,
        )
    }
}
