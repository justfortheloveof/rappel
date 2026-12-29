//! Linux OS handles: the clipboard threads — one Wayland data-control
//! monitor and one owner-side writer — and the Hyprland environment gate.

use std::panic::{self, AssertUnwindSafe};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use rappel_core::{CapturedContent, RestoreOutcome, ShellError, WakeSignal};
use wl_clipboard_rs::copy::{self, MimeType, Source};
use wl_clipboard_rs::paste::{self, Seat};
use wl_clipboard_rs::watch::{self, CancelHandle, ClipboardEvent, Watcher};

use crate::bounded_read::read_bounded;
use crate::echo::{EchoGuard, Observation};
use crate::ipc;
use crate::translate::{decode_utf8, select_text_mime};

/// The reconnect backoff the clipboard monitor and the keybind thread share:
/// start here, double, cap here.
pub(crate) const INITIAL_BACKOFF: Duration = Duration::from_millis(100);
pub(crate) const MAX_BACKOFF: Duration = Duration::from_secs(30);
const STOP_POLL: Duration = Duration::from_millis(50);

/// Commands from the UI to the clipboard owner.
enum Command {
    Write { text: String },
    Stop,
}

/// The OS handles and threads behind [`crate::LinuxShell`].
pub(crate) struct ClipboardAdapter {
    commands: Sender<Command>,
    captures: Receiver<CapturedContent>,
    outcomes: Receiver<RestoreOutcome>,
    guard: Arc<Mutex<EchoGuard>>,
    stopping: Arc<AtomicBool>,
    cancel: Arc<Mutex<Option<CancelHandle>>>,
    monitor: Option<JoinHandle<()>>,
    owner: Option<JoinHandle<()>>,
}

impl Drop for ClipboardAdapter {
    fn drop(&mut self) {
        self.shutdown();
    }
}

impl ClipboardAdapter {
    /// The monitor is created here so a startup failure reaches the app's
    /// existing "clipboard monitor did not start" log.
    pub(crate) fn start(wake: WakeSignal) -> Result<Self, ShellError> {
        Self::start_with(wake, new_monitor, copy_text)
    }

    /// Takes the monitor creation and copy operation as parameters so the
    /// failure mapping and panic handling are testable without a Wayland
    /// socket.
    fn start_with<F, C>(wake: WakeSignal, create_monitor: F, copy: C) -> Result<Self, ShellError>
    where
        F: FnOnce() -> Result<Watcher, paste::Error>,
        C: FnMut(&str) -> Result<(), copy::Error> + Send + 'static,
    {
        let monitor = create_monitor().map_err(|error| ShellError::Monitor(error.to_string()))?;
        let cancel = Arc::new(Mutex::new(Some(monitor.cancel_handle())));
        let guard = Arc::new(Mutex::new(EchoGuard::new()));
        let stopping = Arc::new(AtomicBool::new(false));
        let (commands, command_rx) = mpsc::channel();
        let (capture_tx, captures) = mpsc::channel();
        let (outcome_tx, outcomes) = mpsc::channel();

        let owner = thread::Builder::new()
            .name("rappel-clipboard-owner".to_owned())
            .spawn({
                let wake = Arc::clone(&wake);
                let guard = Arc::clone(&guard);
                move || run_owner(command_rx, guard, outcome_tx, wake, copy)
            })
            .map_err(|error| ShellError::Write(error.to_string()))?;

        let monitor_thread = thread::Builder::new()
            .name("rappel-clipboard-monitor".to_owned())
            .spawn({
                let wake = Arc::clone(&wake);
                let guard = Arc::clone(&guard);
                let stopping = Arc::clone(&stopping);
                let cancel = Arc::clone(&cancel);
                move || run_monitor(monitor, wake, capture_tx, guard, stopping, cancel)
            })
            .map_err(|error| ShellError::Monitor(error.to_string()))?;

        Ok(Self {
            commands,
            captures,
            outcomes,
            guard,
            stopping,
            cancel,
            monitor: Some(monitor_thread),
            owner: Some(owner),
        })
    }

    /// Arms the echo expectation, then queues the write for the owner without
    /// waiting: the render loop must never block on the clipboard. A write
    /// that cannot be queued is an immediate error and disarms its expectation;
    /// a queued write reports its outcome later through
    /// [`Self::try_take_restore_outcome`]. Only the Display text reaches the
    /// clipboard: this shell records no formats.
    pub(crate) fn write(&self, content: CapturedContent) -> Result<(), ShellError> {
        let text = write_text(&content);
        lock(&self.guard).write(&text, Instant::now());

        if self
            .commands
            .send(Command::Write { text: text.clone() })
            .is_err()
        {
            // A write that never reached the clipboard must not leave an
            // expectation that could swallow a later capture.
            lock(&self.guard).write_failed(&text);
            return Err(ShellError::Stopped);
        }
        Ok(())
    }

    pub(crate) fn try_take_capture(&mut self) -> Option<CapturedContent> {
        self.captures.try_recv().ok()
    }

    pub(crate) fn try_take_restore_outcome(&mut self) -> Option<RestoreOutcome> {
        self.outcomes.try_recv().ok()
    }

    /// Cancel-then-join; repeated calls do nothing. Setting the flag before
    /// publishing the cancel handle closes the restart race: a reconnecting
    /// monitor checks it while holding the same mutex before installing a new
    /// handle.
    pub(crate) fn shutdown(&mut self) {
        if self.stopping.swap(true, Ordering::AcqRel) {
            return;
        }
        if let Some(handle) = lock(&self.cancel).take() {
            handle.cancel();
        }
        let _ = self.commands.send(Command::Stop);
        if let Some(owner) = self.owner.take() {
            let _ = owner.join();
        }
        if let Some(monitor) = self.monitor.take() {
            let _ = monitor.join();
        }
    }
}

fn new_monitor() -> Result<Watcher, paste::Error> {
    Watcher::new(watch::ClipboardType::Regular, Seat::Unspecified)
}

fn copy_text(text: &str) -> Result<(), copy::Error> {
    copy::Options::new().copy(
        Source::Bytes(text.as_bytes().to_vec().into()),
        MimeType::Text,
    )
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// Only this thread calls into `copy`; its serve thread outlives the call.
/// Each write reports its outcome asynchronously, sending before waking so a
/// frame that wakes can drain the outcome immediately.
fn run_owner<C>(
    commands: Receiver<Command>,
    guard: Arc<Mutex<EchoGuard>>,
    outcomes: Sender<RestoreOutcome>,
    wake: WakeSignal,
    mut copy: C,
) where
    C: FnMut(&str) -> Result<(), copy::Error>,
{
    while let Ok(command) = commands.recv() {
        match command {
            Command::Write { text } => {
                // Non-foreground copy serves requests on a background thread
                // and returns. Written content dies with this process; no
                // in-process owner can outlive it.
                let outcome = match panic::catch_unwind(AssertUnwindSafe(|| copy(&text))) {
                    Ok(Ok(())) => RestoreOutcome::Accepted,
                    Ok(Err(error)) => {
                        tracing::error!("clipboard write failed: {error}");
                        RestoreOutcome::Rejected
                    }
                    // The process-wide panic hook already logged the panic.
                    Err(_) => RestoreOutcome::Rejected,
                };
                if outcome == RestoreOutcome::Rejected {
                    // A write that never reached the clipboard must not leave an
                    // expectation that could swallow a later capture.
                    lock(&guard).write_failed(&text);
                }
                if outcomes.send(outcome).is_ok() {
                    wake();
                }
            }
            Command::Stop => break,
        }
    }
}

/// `Watcher` is Send but its event queue belongs to this one thread, so every
/// recreation happens here too.
fn run_monitor(
    mut monitor: Watcher,
    wake: WakeSignal,
    captures: Sender<CapturedContent>,
    guard: Arc<Mutex<EchoGuard>>,
    stopping: Arc<AtomicBool>,
    cancel: Arc<Mutex<Option<CancelHandle>>>,
) {
    let mut backoff = INITIAL_BACKOFF;
    // `Watcher::new` replays the current selection as its first event. Skip it
    // for every instance, including recreated ones: no startup Capture.
    let mut skip_first = true;

    while !stopping.load(Ordering::Acquire) {
        match monitor.next_event() {
            Ok(None) => break, // cancelled by shutdown
            Ok(Some(event)) => {
                if !skip_first {
                    handle_event(event, &guard, &captures, &wake, &stopping);
                }
                skip_first = false;
                backoff = INITIAL_BACKOFF;
            }
            Err(error) => {
                if stopping.load(Ordering::Acquire) {
                    break;
                }
                // One ERROR per connection-loss occurrence; retries stay quiet.
                tracing::error!("clipboard monitor connection lost: {error}");
                let Some(replacement) = reconnect(&mut backoff, &stopping, &cancel) else {
                    break;
                };
                monitor = replacement;
                skip_first = true;
            }
        }
    }
}

fn reconnect(
    backoff: &mut Duration,
    stopping: &AtomicBool,
    cancel: &Mutex<Option<CancelHandle>>,
) -> Option<Watcher> {
    loop {
        let delay = *backoff;
        *backoff = (*backoff * 2).min(MAX_BACKOFF);
        if !sleep_unless_stopped(delay, stopping) {
            return None;
        }
        // A failed creation is a quiet retry; the loss itself was logged once.
        if let Ok(monitor) = new_monitor() {
            *backoff = INITIAL_BACKOFF;
            let handle = monitor.cancel_handle();
            let mut slot = lock(cancel);
            // The shutdown flag may have been set while we were connecting.
            if stopping.load(Ordering::Acquire) {
                return None;
            }
            *slot = Some(handle);
            return Some(monitor);
        }
    }
}

/// Sleep in short slices so shutdown never waits out a 30 s backoff.
pub(crate) fn sleep_unless_stopped(duration: Duration, stopping: &AtomicBool) -> bool {
    let mut remaining = duration;
    while !remaining.is_zero() {
        if stopping.load(Ordering::Acquire) {
            return false;
        }
        let slice = remaining.min(STOP_POLL);
        thread::sleep(slice);
        remaining -= slice;
    }
    !stopping.load(Ordering::Acquire)
}

fn handle_event(
    event: ClipboardEvent<'_>,
    guard: &Mutex<EchoGuard>,
    captures: &Sender<CapturedContent>,
    wake: &WakeSignal,
    stopping: &AtomicBool,
) {
    let ClipboardEvent::Changed {
        mime_types,
        mut offer,
        ..
    } = event
    else {
        return;
    };
    let Some(mime) = select_text_mime(&mime_types) else {
        return;
    };

    // Keep the offer alive until the bounded read finishes: dropping the
    // Wayland offer mid-transfer is untested upstream. The read runs inline on
    // this monitor thread and polls the pipe descriptor for the whole offer.
    let Ok(mut reader) = offer.receive(mime) else {
        return;
    };
    let Some(bytes) = read_bounded(&mut reader, stopping) else {
        return;
    };
    drop(offer);
    let Some(text) = decode_utf8(bytes) else {
        return;
    };

    let observation = lock(guard).observe(Some(text), Instant::now());
    if let Observation::Capture(text) = observation
        && captures.send(CapturedContent::text(text)).is_ok()
    {
        wake();
    }
}

/// The only part of a capture this shell writes: its Display text.
fn write_text(content: &CapturedContent) -> String {
    content.display_text().to_owned()
}

/// Reads the Hyprland IPC gate from the process environment: the instance
/// signature and the runtime dir together yield the socket path, judged by
/// the pure [`ipc::IpcAvailability::from_values`].
pub(crate) fn hyprland_availability() -> ipc::IpcAvailability {
    ipc::IpcAvailability::from_values(
        std::env::var("HYPRLAND_INSTANCE_SIGNATURE").ok().as_deref(),
        std::env::var("XDG_RUNTIME_DIR").ok().as_deref(),
    )
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::mpsc::{self, Receiver, Sender};
    use std::sync::{Arc, Mutex};
    use std::thread::{self, JoinHandle};
    use std::time::{Duration, Instant};

    use rappel_core::{
        Bundle, CapturedContent, ContentFingerprint, FormatRole, Kind, Representation,
        RestoreOutcome, ShellError, WakeSignal,
    };
    use wl_clipboard_rs::{copy, paste};

    use crate::echo::{EchoGuard, Observation};

    use super::{ClipboardAdapter, Command, copy_text, lock, run_owner, write_text};

    /// Drives the production owner loop with an injected copy operation and
    /// checks that each wake observes its outcome, which was sent first.
    struct OwnerHarness {
        commands: Sender<Command>,
        guard: Arc<Mutex<EchoGuard>>,
        wakes: Arc<AtomicUsize>,
        observed: Receiver<Option<RestoreOutcome>>,
        outcomes: Arc<Mutex<Receiver<RestoreOutcome>>>,
        owner: Option<JoinHandle<()>>,
    }

    impl OwnerHarness {
        fn start<C>(copy: C) -> Self
        where
            C: FnMut(&str) -> Result<(), copy::Error> + Send + 'static,
        {
            let guard = Arc::new(Mutex::new(EchoGuard::new()));
            let (commands, command_rx) = mpsc::channel();
            let (outcome_tx, outcome_rx) = mpsc::channel();
            let outcomes = Arc::new(Mutex::new(outcome_rx));
            let (observed_tx, observed) = mpsc::channel();
            let wakes = Arc::new(AtomicUsize::new(0));
            let wake: WakeSignal = {
                let outcomes = Arc::clone(&outcomes);
                let wakes = Arc::clone(&wakes);
                Arc::new(move || {
                    wakes.fetch_add(1, Ordering::SeqCst);
                    let outcome = lock(&outcomes).try_recv().ok();
                    let _ = observed_tx.send(outcome);
                })
            };
            let owner = thread::Builder::new()
                .name("rappel-clipboard-owner-test".to_owned())
                .spawn({
                    let guard = Arc::clone(&guard);
                    move || run_owner(command_rx, guard, outcome_tx, wake, copy)
                })
                .expect("spawn the owner thread");
            Self {
                commands,
                guard,
                wakes,
                observed,
                outcomes,
                owner: Some(owner),
            }
        }

        fn write(&self, text: &str) {
            lock(&self.guard).write(text, Instant::now());
            self.commands
                .send(Command::Write {
                    text: text.to_owned(),
                })
                .expect("queue a write");
        }

        fn next_wake(&self) -> Option<RestoreOutcome> {
            self.observed
                .recv_timeout(Duration::from_secs(2))
                .expect("the owner never woke")
        }

        fn stop(mut self) -> (usize, Vec<Option<RestoreOutcome>>) {
            self.commands.send(Command::Stop).expect("stop the owner");
            self.owner
                .take()
                .expect("the owner thread")
                .join()
                .expect("the owner thread panicked");
            let mut extra_wakes = Vec::new();
            while let Ok(outcome) = self.observed.try_recv() {
                extra_wakes.push(outcome);
            }
            assert!(
                lock(&self.outcomes).try_recv().is_err(),
                "the owner sent an outcome without a wake"
            );
            let wakes = self.wakes.load(Ordering::SeqCst);
            (wakes, extra_wakes)
        }
    }

    #[test]
    fn a_panicking_copy_yields_one_rejected_and_one_wake_and_disarms_its_expectation() {
        let owner = OwnerHarness::start(|text| {
            if text == "boom" {
                panic!("injected copy panic");
            }
            Ok(())
        });

        owner.write("boom");

        assert_eq!(owner.next_wake(), Some(RestoreOutcome::Rejected));
        assert_eq!(
            lock(&owner.guard).observe(Some("boom".into()), Instant::now()),
            Observation::Capture("boom".into())
        );
        let (wakes, extra_wakes) = owner.stop();
        assert!(
            extra_wakes.is_empty(),
            "unexpected extra wakes: {extra_wakes:?}"
        );
        assert_eq!(wakes, 1, "a panicking copy must wake exactly once");
    }

    #[test]
    fn the_owner_keeps_serving_writes_after_a_panicking_copy() {
        let owner = OwnerHarness::start(|text| {
            if text == "boom" {
                panic!("injected copy panic");
            }
            Ok(())
        });

        owner.write("boom");
        assert_eq!(owner.next_wake(), Some(RestoreOutcome::Rejected));
        owner.write("after");
        assert_eq!(owner.next_wake(), Some(RestoreOutcome::Accepted));
        let (wakes, extra_wakes) = owner.stop();
        assert!(
            extra_wakes.is_empty(),
            "unexpected extra wakes: {extra_wakes:?}"
        );
        assert_eq!(wakes, 2, "each write must wake exactly once");
    }

    #[test]
    fn monitor_start_failure_maps_to_a_monitor_error() {
        let result =
            ClipboardAdapter::start_with(Arc::new(|| {}), || Err(paste::Error::NoSeats), copy_text);

        assert!(matches!(
            result,
            Err(ShellError::Monitor(ref message)) if message == "There are no seats"
        ));
    }

    #[test]
    fn the_write_path_uses_the_display_text_not_the_bundle() {
        // Linux never records a Bundle, but the write surface is shared: a
        // content that carries one still writes only its Display text.
        let content = CapturedContent::new(
            "display",
            Kind::Image,
            Bundle::new(vec![Representation::with_role(
                1,
                "PNG",
                Some(3),
                Some(Arc::from(vec![9u8, 8, 7])),
                FormatRole::Content,
            )]),
            None,
            ContentFingerprint::of_display_text("display"),
        );
        assert!(
            content
                .bundle()
                .get(0)
                .is_some_and(Representation::is_retained),
            "the capture must carry a retained block for this test to mean anything"
        );
        assert_eq!(write_text(&content), "display");
    }
}
