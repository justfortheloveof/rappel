//! Shared clipboard mailbox between the UI thread, the monitor and the owner.
//!
//! The mailbox coalesces monitor notifications into one pending-change flag,
//! keeps queued writes in FIFO order, carries the stop flag and tracks whether
//! an owner is alive to process work. It is plain std synchronization so host
//! tests can drive it synchronously. The owner can also wait with a deadline
//! while a clipboard retry is pending.

use std::collections::VecDeque;
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::Instant;

use rappel_core::{CapturedContent, ShellError};

use super::clock::Clock;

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
    outstanding: usize,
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
        let mut state = lock(&self.shared);
        state.pending_change = true;
        self.shared.changed.notify_one();
    }

    /// Queues a write unless the mailbox stopped or has no live owner.
    pub(crate) fn write(&self, content: CapturedContent) -> Result<(), ShellError> {
        let mut state = lock(&self.shared);
        if state.stopped || !state.owner_alive {
            return Err(ShellError::Stopped);
        }
        state.writes.push_back(content);
        state.outstanding += 1;
        self.shared.changed.notify_one();
        Ok(())
    }

    /// Marks one accepted write's outcome as delivered.
    pub(crate) fn complete_write(&self) {
        let mut state = lock(&self.shared);
        debug_assert!(state.outstanding > 0);
        state.outstanding = state.outstanding.saturating_sub(1);
    }

    /// Stops the owner; no queued work runs afterwards.
    pub(crate) fn stop(&self) {
        let mut state = lock(&self.shared);
        state.stopped = true;
        self.shared.changed.notify_all();
    }

    /// Marks an owner alive until the returned lease is dropped.
    #[cfg(test)]
    pub(crate) fn acquire_owner(&self) -> OwnerLease {
        self.acquire_owner_with(|_| {})
    }

    /// Marks an owner alive, reporting outstanding writes if it ends unexpectedly.
    pub(crate) fn acquire_owner_with<F: FnOnce(usize) + 'static>(
        &self,
        on_unexpected_end: F,
    ) -> OwnerLease {
        let mut state = lock(&self.shared);
        state.owner_alive = true;
        OwnerLease {
            shared: Arc::clone(&self.shared),
            on_unexpected_end: Some(Box::new(on_unexpected_end)),
        }
    }

    /// Blocks until the owner has work or must stop.
    #[cfg(any(target_os = "windows", test))]
    pub(crate) fn next(&self) -> Work {
        let mut state = lock(&self.shared);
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

    /// Waits until the deadline for ready work, returning `None` when the
    /// deadline passes with no work ready.
    pub(crate) fn next_until<C: Clock + ?Sized>(
        &self,
        deadline: Instant,
        clock: &C,
    ) -> Option<Work> {
        let mut state = lock(&self.shared);
        loop {
            if let Some(work) = take_ready(&mut state) {
                return Some(work);
            }
            let now = clock.now();
            if now >= deadline {
                return None;
            }
            let remaining = deadline.saturating_duration_since(now);
            let (guard, _) = self
                .shared
                .changed
                .wait_timeout(state, remaining)
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            state = guard;
        }
    }

    /// Non-blocking sibling of the blocking loop for synchronous tests.
    #[cfg(test)]
    pub(crate) fn try_next(&self) -> Option<Work> {
        take_ready(&mut lock(&self.shared))
    }

    #[cfg(test)]
    pub(crate) fn outstanding_writes(&self) -> usize {
        lock(&self.shared).outstanding
    }
}

/// Locks the shared state, recovering from a poisoned lock.
fn lock(shared: &Shared) -> MutexGuard<'_, State> {
    shared
        .state
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// Keeps the mailbox's owner liveness set while the owner runs.
pub(crate) struct OwnerLease {
    shared: Arc<Shared>,
    on_unexpected_end: Option<Box<dyn FnOnce(usize)>>,
}

impl Drop for OwnerLease {
    fn drop(&mut self) {
        let unexpected = {
            let mut state = lock(&self.shared);
            state.owner_alive = false;
            let outstanding = std::mem::take(&mut state.outstanding);
            state.writes.clear();
            let unexpected = (!state.stopped).then_some(outstanding);
            self.shared.changed.notify_all();
            unexpected
        };
        if let Some(outstanding) = unexpected
            && let Some(report) = self.on_unexpected_end.take()
        {
            report(outstanding);
        }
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

#[cfg(test)]
mod tests {
    use std::sync::mpsc;
    use std::sync::{Arc, Barrier};
    use std::thread;
    use std::time::{Duration, Instant};

    use rappel_core::CapturedContent;

    use super::super::clock::{Clock, SystemClock};
    use super::*;

    const WAIT_LIMIT: Duration = Duration::from_secs(2);

    #[derive(Clone, Copy)]
    enum Action {
        Change,
        Write,
        Stop,
    }

    impl Action {
        fn name(self) -> &'static str {
            match self {
                Self::Change => "change",
                Self::Write => "write",
                Self::Stop => "stop",
            }
        }

        fn trigger(self, mailbox: &Mailbox) {
            match self {
                Self::Change => mailbox.request_change(),
                Self::Write => mailbox
                    .write(CapturedContent::text("content"))
                    .expect("the owner is alive"),
                Self::Stop => mailbox.stop(),
            }
        }

        fn matches(self, work: &Work) -> bool {
            match self {
                Self::Change => matches!(work, Work::Change),
                Self::Write => matches!(work, Work::Write(_)),
                Self::Stop => matches!(work, Work::Stop),
            }
        }
    }

    #[test]
    fn next_until_with_an_expired_deadline_returns_ready_work_in_priority_order() {
        let mailbox = Mailbox::new();
        let _lease = mailbox.acquire_owner();
        let clock = SystemClock;
        let expired = clock.now() - Duration::from_millis(1);

        mailbox
            .write(CapturedContent::text("first"))
            .expect("the owner is alive");
        mailbox.request_change();
        assert!(matches!(
            mailbox.next_until(expired, &clock),
            Some(Work::Change)
        ));
        assert!(matches!(
            mailbox.next_until(expired, &clock),
            Some(Work::Write(_))
        ));

        mailbox
            .write(CapturedContent::text("second"))
            .expect("the owner is alive");
        mailbox.request_change();
        mailbox.stop();
        assert!(matches!(
            mailbox.next_until(expired, &clock),
            Some(Work::Stop)
        ));
    }

    #[test]
    fn next_until_with_an_expired_deadline_and_no_work_returns_none_immediately() {
        let mailbox = Mailbox::new();
        let _lease = mailbox.acquire_owner();
        let clock = SystemClock;
        let expired = clock.now() - Duration::from_millis(1);

        assert!(mailbox.next_until(expired, &clock).is_none());
    }

    #[test]
    fn next_until_times_out_after_a_short_deadline_with_no_work() {
        let mailbox = Mailbox::new();
        let _lease = mailbox.acquire_owner();
        let clock = SystemClock;
        let deadline = clock.now() + Duration::from_millis(5);

        assert!(mailbox.next_until(deadline, &clock).is_none());
        assert!(clock.now() >= deadline);
    }

    fn record_counts() -> (Arc<Mutex<Vec<usize>>>, impl FnOnce(usize) + 'static) {
        let counts = Arc::new(Mutex::new(Vec::new()));
        let target = Arc::clone(&counts);
        (counts, move |count| target.lock().unwrap().push(count))
    }

    #[test]
    fn unexpected_owner_end_reports_queued_and_in_progress_writes_once() {
        let mailbox = Mailbox::new();
        let (reported, recorder) = record_counts();
        let lease = mailbox.acquire_owner_with(recorder);
        mailbox
            .write(CapturedContent::text("first"))
            .expect("the owner is alive");
        mailbox
            .write(CapturedContent::text("second"))
            .expect("the owner is alive");
        mailbox
            .write(CapturedContent::text("third"))
            .expect("the owner is alive");
        assert!(matches!(mailbox.try_next(), Some(Work::Write(_))));

        drop(lease);

        assert_eq!(*reported.lock().unwrap(), vec![3]);
        assert_eq!(
            mailbox.write(CapturedContent::text("late")),
            Err(ShellError::Stopped)
        );
    }

    #[test]
    fn completed_writes_are_not_reported_on_unexpected_owner_end() {
        let mailbox = Mailbox::new();
        let (reported, recorder) = record_counts();
        let lease = mailbox.acquire_owner_with(recorder);
        mailbox
            .write(CapturedContent::text("first"))
            .expect("the owner is alive");
        mailbox
            .write(CapturedContent::text("second"))
            .expect("the owner is alive");
        assert!(matches!(mailbox.try_next(), Some(Work::Write(_))));

        mailbox.complete_write();
        drop(lease);

        assert_eq!(*reported.lock().unwrap(), vec![1]);
    }

    #[test]
    fn unexpected_owner_end_with_zero_outstanding_still_reports() {
        let mailbox = Mailbox::new();
        let (reported, recorder) = record_counts();
        let lease = mailbox.acquire_owner_with(recorder);

        drop(lease);

        assert_eq!(*reported.lock().unwrap(), vec![0]);
    }

    #[test]
    fn stop_drops_queued_writes_without_reporting_an_unexpected_end() {
        let mailbox = Mailbox::new();
        let (reported, recorder) = record_counts();
        let lease = mailbox.acquire_owner_with(recorder);
        mailbox
            .write(CapturedContent::text("first"))
            .expect("the owner is alive");
        mailbox
            .write(CapturedContent::text("second"))
            .expect("the owner is alive");
        mailbox.stop();

        drop(lease);

        assert!(reported.lock().unwrap().is_empty());
        assert_eq!(
            mailbox.write(CapturedContent::text("late")),
            Err(ShellError::Stopped)
        );
    }

    #[test]
    fn a_write_racing_the_owner_end_is_either_reported_or_stopped() {
        for _ in 0..64 {
            let mailbox = Mailbox::new();
            let (reported, recorder) = record_counts();
            let lease = mailbox.acquire_owner_with(recorder);
            let barrier = Arc::new(Barrier::new(2));
            let writer_mailbox = mailbox.clone();
            let writer_barrier = Arc::clone(&barrier);
            let writer = thread::spawn(move || {
                writer_barrier.wait();
                writer_mailbox.write(CapturedContent::text("racing"))
            });

            barrier.wait();
            drop(lease);
            let result = writer.join().expect("the writer finishes");

            {
                let reported = reported.lock().unwrap();
                assert_eq!(reported.len(), 1, "the reporter runs once");
                match result {
                    Ok(()) => {
                        assert_eq!(reported[0], 1, "an accepted write is reported");
                    }
                    Err(ShellError::Stopped) => {
                        assert_eq!(reported[0], 0, "a refused write is not reported");
                    }
                    Err(other) => panic!("unexpected write error: {other:?}"),
                }
            }
            assert_eq!(
                mailbox.write(CapturedContent::text("late")),
                Err(ShellError::Stopped)
            );
        }
    }

    #[test]
    fn next_until_is_woken_promptly_by_change_write_and_stop() {
        for action in [Action::Change, Action::Write, Action::Stop] {
            let mailbox = Mailbox::new();
            let _lease = mailbox.acquire_owner();
            let waiting = mailbox.clone();
            let deadline = SystemClock.now() + Duration::from_secs(5);
            let (started_tx, started_rx) = mpsc::channel();
            let waiter = thread::spawn(move || {
                let _ = started_tx.send(());
                waiting.next_until(deadline, &SystemClock)
            });
            started_rx
                .recv_timeout(WAIT_LIMIT)
                .expect("the waiting thread started");
            action.trigger(&mailbox);
            let triggered = Instant::now();
            let work = waiter
                .join()
                .expect("the waiting thread finished")
                .expect("the wait returned work");
            assert!(
                action.matches(&work),
                "the wait returned the expected {} work",
                action.name()
            );
            assert!(
                triggered.elapsed() < WAIT_LIMIT,
                "the wait was woken promptly for {}",
                action.name()
            );
        }
    }
}
