//! Shell harness, wake signal and bounded waits for real clipboard tests.

use std::collections::VecDeque;
use std::panic::{self, AssertUnwindSafe};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use rappel_core::{
    CapturedContent, NativeShell, RestoreOutcome, ShellError, SizeBudget, WakeSignal,
};

use crate::WindowsShell;

use super::fixture::{Fixture, FixtureItem};
use super::{EVENT_DEADLINE, SuiteGuard, TimeoutReport};

/// A signal counter that wakes bounded waits without losing notifications.
pub(super) struct WakeHandle {
    state: Arc<(Mutex<u64>, Condvar)>,
}

impl WakeHandle {
    fn new() -> Self {
        Self {
            state: Arc::new((Mutex::new(0), Condvar::new())),
        }
    }

    fn lock(&self) -> MutexGuard<'_, u64> {
        self.state
            .0
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// Builds a wake callback that increments the generation and wakes waiters.
    pub(super) fn wake_signal(&self) -> WakeSignal {
        let state = Arc::clone(&self.state);
        Arc::new(move || {
            let mut generation = state
                .0
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            *generation = generation.wrapping_add(1);
            state.1.notify_all();
        })
    }

    /// Number of wake calls observed so far.
    pub(super) fn count(&self) -> u64 {
        *self.lock()
    }

    /// Waits until the generation moves past `last_generation` or `timeout`
    /// elapses.
    pub(super) fn wait_for_change(&self, last_generation: u64, timeout: Duration) -> bool {
        let deadline = Instant::now() + timeout;
        let mut generation = self.lock();
        loop {
            if *generation != last_generation {
                return true;
            }
            let now = Instant::now();
            if now >= deadline {
                return false;
            }
            let remaining = deadline.saturating_duration_since(now);
            let (next, wait_result) = self
                .state
                .1
                .wait_timeout(generation, remaining)
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            generation = next;
            if wait_result.timed_out() && *generation == last_generation {
                return false;
            }
        }
    }
}

/// One started shell, its fixture, the queues already drained from it and the
/// suite lock held until the harness drops.
pub(super) struct ShellHarness {
    shell: WindowsShell,
    wake: WakeHandle,
    fixture: Fixture,
    pending_captures: VecDeque<CapturedContent>,
    pending_outcomes: VecDeque<RestoreOutcome>,
    _suite: SuiteGuard,
}

impl ShellHarness {
    /// Clears the clipboard, then starts the real Windows shell while holding
    /// the suite lock.
    pub(super) fn start(suite: SuiteGuard, size_budget: SizeBudget) -> Self {
        let fixture = Fixture::new();
        let mut shell = WindowsShell::new();
        let wake = WakeHandle::new();
        if let Err(error) = NativeShell::start(&mut shell, wake.wake_signal(), size_budget) {
            panic!("failed to start the Windows shell: {error}");
        }
        Self {
            shell,
            wake,
            fixture,
            pending_captures: VecDeque::new(),
            pending_outcomes: VecDeque::new(),
            _suite: suite,
        }
    }

    pub(super) fn fixture(&self) -> &Fixture {
        &self.fixture
    }

    /// Replaces the size budget the next capture reads.
    pub(super) fn set_size_budget(&self, size_budget: SizeBudget) {
        NativeShell::set_size_budget(&self.shell, size_budget);
    }

    /// Replaces the clipboard content with a case's raw blocks and reports the
    /// case and clipboard state on failure.
    pub(super) fn set_blocks(&self, case: &str, blocks: &[(u32, Vec<u8>)]) {
        if let Err(error) = self.fixture.set_blocks(blocks) {
            let clipboard = self.clipboard_summary();
            panic!("{case}: could not set clipboard blocks: {error}; clipboard: {clipboard}");
        }
    }

    /// Replaces the clipboard content with a case's items and reports the case
    /// and clipboard state on failure.
    pub(super) fn set_items(&self, case: &str, items: &[FixtureItem]) {
        if let Err(error) = self.fixture.try_set_items(items) {
            let clipboard = self.clipboard_summary();
            panic!("{case}: could not set clipboard items: {error}; clipboard: {clipboard}");
        }
    }

    /// Queues a write through the public shell interface.
    pub(super) fn write(&self, content: CapturedContent) -> Result<(), ShellError> {
        NativeShell::write(&self.shell, content)
    }

    /// Drains one capture, waiting no longer than the event deadline.
    pub(super) fn await_capture(&mut self, row: &str) -> CapturedContent {
        if let Some(capture) = self.pending_captures.pop_front() {
            return capture;
        }
        self.wait_bounded(row, "a clipboard capture", |harness| {
            harness.drain_queues();
            harness.pending_captures.pop_front()
        })
    }

    /// Drains one restore outcome, waiting no longer than the event deadline.
    pub(super) fn await_restore_outcome(&mut self, row: &str) -> RestoreOutcome {
        if let Some(outcome) = self.pending_outcomes.pop_front() {
            return outcome;
        }
        self.wait_bounded(row, "a restore outcome", |harness| {
            harness.drain_queues();
            harness.pending_outcomes.pop_front()
        })
    }

    /// Stops the clipboard threads; repeated calls are harmless.
    pub(super) fn shutdown(&mut self) {
        NativeShell::shutdown(&mut self.shell);
    }

    fn drain_queues(&mut self) {
        while let Some(capture) = NativeShell::try_take_capture(&mut self.shell) {
            self.pending_captures.push_back(capture);
        }
        while let Some(outcome) = NativeShell::try_take_restore_outcome(&mut self.shell) {
            self.pending_outcomes.push_back(outcome);
        }
    }

    fn wait_bounded<T>(
        &mut self,
        row: &str,
        condition: &str,
        mut poll: impl FnMut(&mut ShellHarness) -> Option<T>,
    ) -> T {
        let started = Instant::now();
        let end = started + EVENT_DEADLINE;
        loop {
            let last_generation = self.wake.count();
            if let Some(value) = poll(self) {
                return value;
            }
            let now = Instant::now();
            if now >= end {
                let clipboard = self.clipboard_summary();
                let report = TimeoutReport {
                    row,
                    condition,
                    elapsed: started.elapsed(),
                    deadline: EVENT_DEADLINE,
                    clipboard: &clipboard,
                    pending_captures: self.pending_captures.len(),
                    pending_outcomes: self.pending_outcomes.len(),
                    wakes: self.wake.count(),
                };
                panic!("{}", report.message());
            }
            self.wake
                .wait_for_change(last_generation, end.saturating_duration_since(now));
        }
    }

    /// Reads a clipboard summary for diagnostics without panicking on a busy or
    /// failed fixture snapshot.
    fn clipboard_summary(&self) -> String {
        match panic::catch_unwind(AssertUnwindSafe(|| {
            self.fixture.snapshot("clipboard summary").summary()
        })) {
            Ok(summary) => summary,
            Err(_) => "clipboard snapshot unavailable".to_owned(),
        }
    }
}

impl Drop for ShellHarness {
    fn drop(&mut self) {
        let _ = panic::catch_unwind(AssertUnwindSafe(|| self.shutdown()));
    }
}
