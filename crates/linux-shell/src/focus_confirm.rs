//! The post-summon focus-loss confirmation: the short-lived background query
//! that decides whether a focus-loss edge deferred by the churn guard is
//! genuine (the window really left the active spot) or churn from the summon's
//! own window move.
//!
//! Why it exists: the churn guard defers focus-loss edges for a window of
//! time after an executed summon, but deferring is not deciding — a deferred
//! edge is either the summon's own churn or a genuine away-click. The blind
//! drop treated both alike. The confirmation answers the question the guard
//! cannot: it waits out the churn, then asks the compositor whether this
//! window is still the active one. A genuine loss raises the one-shot verdict
//! the frame loop takes; churn is dropped silently.
//!
//! The verdict is the actuation; the wakes are a safety net only, mirroring
//! the workspace watcher: egui's repaint guard can swallow a cross-thread
//! wake, so retries land once a pass has reset that latch. The pending verdict
//! survives until a pass consumes it, so the judgement stays correct whenever
//! a pass runs.
//!
//! A failed query fails open: it does not hide, and the pending slot is
//! cleared whatever the answer, so a later genuine edge still confirms. The
//! failure stays quiet — the underlying IPC problem is already logged where it
//! happens (the summon or hide that owns the socket), matching the shell's
//! quiet degradation.

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::Duration;

use rappel_core::{ShellError, WakeSignal};

use crate::ipc_runtime::{self, IpcLimits};
use crate::platform;

/// How long the confirmation waits before querying: the summon's focus churn
/// settles within a few milliseconds (measured: the spurious `Focused(false)`
/// edge at +3 ms, the window active at +4 ms), so a 50 ms wait lets the churn
/// settle before asking whether the window is still the active one.
const CONFIRM_DELAY: Duration = Duration::from_millis(50);

/// The safety-net wakes fired after a genuine verdict, at ~0 ms, ~200 ms and
/// ~800 ms. They mirror the workspace watcher's wake schedule: egui's repaint
/// guard swallows cross-thread wakes while `repaint_delay` is latched at zero,
/// and a retry lands once a pass has reset that latch. Each retry is a cheap
/// no-op once a pass has already taken the verdict.
const WAKE_RETRIES: [Duration; 2] = [Duration::from_millis(200), Duration::from_millis(600)];

/// What a confirmation's query answer leaves behind: whether to raise the
/// one-shot confirmed-lost verdict and whether to fire the safety-net wakes.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct ConfirmVerdict {
    /// Raise the one-shot confirmed-lost signal.
    confirmed: bool,
    /// Fire the safety-net wakes.
    wakes: bool,
}

/// The verdict a query answer produces. `Ok(false)` — the window is not the
/// active window — is the genuine loss: raise the verdict and wake the frame
/// loop. `Ok(true)` is the summon's own churn: the window is active and
/// focused, streaming frames, so the verdict is consumed within ~16 ms and
/// silence is enough. An `Err` fails open: a query that cannot answer does not
/// hide. The pending slot is cleared whatever the answer, so a failure cannot
/// block a later genuine edge.
pub(crate) fn verdict_for(answer: Result<bool, ShellError>) -> ConfirmVerdict {
    match answer {
        Ok(false) => ConfirmVerdict {
            confirmed: true,
            wakes: true,
        },
        _ => ConfirmVerdict {
            confirmed: false,
            wakes: false,
        },
    }
}

/// The confirmation's shared state: the one-shot verdict, the in-flight flag
/// and the stop flag, behind [`crate::LinuxShell`]'s confirmation methods.
pub(crate) struct FocusConfirm {
    confirmed_lost: Arc<AtomicBool>,
    pending: Arc<AtomicBool>,
    stopping: Arc<AtomicBool>,
}

impl FocusConfirm {
    pub(crate) fn new() -> Self {
        Self {
            confirmed_lost: Arc::new(AtomicBool::new(false)),
            pending: Arc::new(AtomicBool::new(false)),
            stopping: Arc::new(AtomicBool::new(false)),
        }
    }

    /// Claims the confirmation slot and spawns the confirm thread. A
    /// confirmation already in flight makes the call a no-op: the deferred
    /// edges coalesce into the running query, which judges the window's
    /// current state rather than the edge that triggered it. A failed spawn
    /// clears the slot again, so it can never be left claimed by a thread that
    /// never ran.
    pub(crate) fn begin(
        &self,
        socket_path: PathBuf,
        pid: u32,
        wake: WakeSignal,
        limits: IpcLimits,
    ) {
        if self
            .pending
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .is_err()
        {
            return;
        }
        let confirmed_lost = Arc::clone(&self.confirmed_lost);
        let pending = Arc::clone(&self.pending);
        let stopping = Arc::clone(&self.stopping);
        let spawned = thread::Builder::new()
            .name("rappel-focus-confirm".to_owned())
            .spawn(move || {
                run(
                    socket_path,
                    pid,
                    wake,
                    limits,
                    confirmed_lost,
                    pending,
                    stopping,
                )
            });
        if let Err(error) = spawned {
            // The thread never ran: release the slot through the shell's own
            // Arc, which points at the same flag the thread would have used.
            self.pending.store(false, Ordering::Release);
            tracing::error!("focus confirmation could not start: {error}");
        }
    }

    /// Takes one confirmed-focus-loss verdict raised by a confirm thread, if
    /// any: the one-shot signal that a deferred edge was a genuine loss.
    pub(crate) fn try_take_confirmed(&self) -> bool {
        self.confirmed_lost.swap(false, Ordering::AcqRel)
    }

    /// Whether a confirmation is in flight.
    pub(crate) fn pending(&self) -> bool {
        self.pending.load(Ordering::Acquire)
    }

    /// Interrupts a running confirmation's wait and wake schedule.
    pub(crate) fn stop(&self) {
        self.stopping.store(true, Ordering::Release);
    }
}

/// The confirm thread: wait out the churn, ask the compositor, then carry out
/// the verdict. The thread is short-lived and detached — the wait is ~50 ms
/// and the wake schedule at most ~0.8 s — and every path clears the pending
/// slot, so a verdict that never comes cannot block a later edge.
fn run(
    socket_path: PathBuf,
    pid: u32,
    wake: WakeSignal,
    limits: IpcLimits,
    confirmed_lost: Arc<AtomicBool>,
    pending: Arc<AtomicBool>,
    stopping: Arc<AtomicBool>,
) {
    if !platform::sleep_unless_stopped(CONFIRM_DELAY, &stopping) {
        pending.store(false, Ordering::Release);
        return;
    }
    let answer = ipc_runtime::active_window_is_app(&socket_path, pid, limits);
    let verdict = verdict_for(answer);
    if verdict.confirmed {
        // Raised before the slot clears, so the earliest pass that runs sees
        // the verdict and the slot clears behind it — no frame can mistake the
        // gap for an idle shell and start a second confirmation.
        confirmed_lost.store(true, Ordering::Release);
    }
    // The slot is cleared whatever the answer: the confirmation is over, so a
    // failed or churned verdict cannot block a later genuine edge.
    pending.store(false, Ordering::Release);
    if verdict.wakes {
        wake();
        for delay in WAKE_RETRIES {
            if !platform::sleep_unless_stopped(delay, &stopping) {
                return;
            }
            wake();
        }
    }
}

#[cfg(test)]
mod tests {
    use rappel_core::ShellError;

    use super::{ConfirmVerdict, verdict_for};

    #[test]
    fn a_window_that_is_not_active_raises_the_confirmed_loss_and_the_wakes() {
        // The genuine loss: the deferred edge judged real — raise the
        // one-shot verdict and wake the frame loop.
        assert_eq!(
            verdict_for(Ok(false)),
            ConfirmVerdict {
                confirmed: true,
                wakes: true,
            }
        );
    }

    #[test]
    fn a_window_that_is_still_active_is_dropped_without_a_signal_or_a_wake() {
        // The summon's own churn: the window is active and focused, streaming
        // frames at 60 fps, so the verdict is consumed within ~16 ms and
        // silence is enough.
        assert_eq!(
            verdict_for(Ok(true)),
            ConfirmVerdict {
                confirmed: false,
                wakes: false,
            }
        );
    }

    #[test]
    fn a_failed_query_fails_open_without_a_signal_or_a_wake() {
        // A query that cannot answer does not hide: no verdict, no wakes.
        // The pending slot is cleared whatever the answer, so a later genuine
        // edge still confirms.
        assert_eq!(
            verdict_for(Err(ShellError::Ipc("connect failed".to_owned()))),
            ConfirmVerdict {
                confirmed: false,
                wakes: false,
            }
        );
    }
}
