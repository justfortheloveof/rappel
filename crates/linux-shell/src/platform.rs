//! Linux OS handles: the clipboard threads — one Wayland data-control
//! watcher and one owner-side writer — and the Hyprland environment gate.

use std::io::Read;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use rappel_core::{CapturedContent, RestoreOutcome};
use wl_clipboard_rs::copy::{self, MimeType, Source};
use wl_clipboard_rs::paste::{self, Seat};
use wl_clipboard_rs::watch::{self, CancelHandle, ClipboardEvent, Watcher};

use crate::echo::{EchoGuard, Observation};
use crate::ipc;
use crate::translate::{decode_utf8, select_text_mime};
use crate::{ShellError, WakeSignal};

const READ_TIMEOUT: Duration = Duration::from_secs(2);
/// The reconnect backoff the clipboard watcher and the keybind thread share:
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
    watcher: Option<JoinHandle<()>>,
    owner: Option<JoinHandle<()>>,
}

impl Drop for ClipboardAdapter {
    fn drop(&mut self) {
        self.shutdown();
    }
}

impl ClipboardAdapter {
    /// The watcher is created here so a startup failure reaches the app's
    /// existing "clipboard monitor did not start" log.
    pub(crate) fn start(wake: WakeSignal) -> Result<Self, ShellError> {
        let watcher = new_watcher().map_err(|error| ShellError::Watcher(error.to_string()))?;
        let cancel = Arc::new(Mutex::new(Some(watcher.cancel_handle())));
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
                move || run_owner(command_rx, guard, outcome_tx, wake)
            })
            .map_err(|error| ShellError::Write(error.to_string()))?;

        let watcher_thread = thread::Builder::new()
            .name("rappel-clipboard-watcher".to_owned())
            .spawn({
                let wake = Arc::clone(&wake);
                let guard = Arc::clone(&guard);
                let stopping = Arc::clone(&stopping);
                let cancel = Arc::clone(&cancel);
                move || run_watcher(watcher, wake, capture_tx, guard, stopping, cancel)
            })
            .map_err(|error| ShellError::Watcher(error.to_string()))?;

        Ok(Self {
            commands,
            captures,
            outcomes,
            guard,
            stopping,
            cancel,
            watcher: Some(watcher_thread),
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
            return Err(ShellError::Write(
                "clipboard adapter is not running".to_owned(),
            ));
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
    /// watcher checks it while holding the same mutex before installing a new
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
        if let Some(watcher) = self.watcher.take() {
            let _ = watcher.join();
        }
    }
}

fn new_watcher() -> Result<Watcher, paste::Error> {
    Watcher::new(watch::ClipboardType::Regular, Seat::Unspecified)
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// Only this thread calls into `copy`; its serve thread outlives the call.
/// Each write reports its outcome asynchronously, sending before waking so a
/// frame that wakes can drain the outcome immediately.
fn run_owner(
    commands: Receiver<Command>,
    guard: Arc<Mutex<EchoGuard>>,
    outcomes: Sender<RestoreOutcome>,
    wake: WakeSignal,
) {
    while let Ok(command) = commands.recv() {
        match command {
            Command::Write { text } => {
                // Non-foreground copy serves requests on a background thread
                // and returns. Written content dies with this process; no
                // in-process owner can outlive it.
                let outcome = match copy::Options::new().copy(
                    Source::Bytes(text.clone().into_bytes().into()),
                    MimeType::Text,
                ) {
                    Ok(()) => RestoreOutcome::Accepted,
                    Err(error) => {
                        tracing::error!("clipboard write failed: {error}");
                        // A write that never reached the clipboard must not
                        // leave an expectation that could swallow a later
                        // capture.
                        lock(&guard).write_failed(&text);
                        RestoreOutcome::Rejected
                    }
                };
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
fn run_watcher(
    mut watcher: Watcher,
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
        match watcher.next_event() {
            Ok(None) => break, // cancelled by shutdown
            Ok(Some(event)) => {
                if !skip_first {
                    handle_event(event, &guard, &captures, &wake);
                }
                skip_first = false;
                backoff = INITIAL_BACKOFF;
            }
            Err(error) => {
                if stopping.load(Ordering::Acquire) {
                    break;
                }
                // One ERROR per connection-loss occurrence; retries stay quiet.
                tracing::error!("clipboard watcher connection lost: {error}");
                let Some(replacement) = reconnect(&mut backoff, &stopping, &cancel) else {
                    break;
                };
                watcher = replacement;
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
        if let Ok(watcher) = new_watcher() {
            *backoff = INITIAL_BACKOFF;
            let handle = watcher.cancel_handle();
            let mut slot = lock(cancel);
            // The shutdown flag may have been set while we were connecting.
            if stopping.load(Ordering::Acquire) {
                return None;
            }
            *slot = Some(handle);
            return Some(watcher);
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
    // Wayland offer mid-transfer is untested upstream. The pipe reader itself
    // owns its fd, so a short-lived helper thread can read it.
    let Ok(reader) = offer.receive(mime) else {
        return;
    };
    let Some(bytes) = read_bounded(reader) else {
        return;
    };
    let Some(text) = decode_utf8(bytes) else {
        return;
    };

    let observation = lock(guard).observe(Some(text), Instant::now());
    if let Observation::Capture(text) = observation
        && captures.send(text_capture(text)).is_ok()
    {
        wake();
    }
}

/// A Linux capture: the copied text as Kind Text, with no Bundle.
fn text_capture(text: String) -> CapturedContent {
    CapturedContent::text(text)
}

/// The only part of a capture this shell writes: its Display text.
fn write_text(content: &CapturedContent) -> String {
    content.display_text().to_owned()
}

/// Bounds a stalled clipboard owner at 2 s. A helper thread may remain blocked
/// on a truly stalled owner — that thread is leaked, accepted as the trade-off
/// for no new dependencies and for watching continuing after the deadline.
fn read_bounded<R: Read + Send + 'static>(mut reader: R) -> Option<Vec<u8>> {
    let (tx, rx) = mpsc::channel();
    thread::Builder::new()
        .name("rappel-clipboard-read".to_owned())
        .spawn(move || {
            let mut bytes = Vec::new();
            let result = reader.read_to_end(&mut bytes).map(|_| bytes);
            let _ = tx.send(result.ok());
        })
        .ok()?;
    rx.recv_timeout(READ_TIMEOUT).ok().flatten()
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
    use std::sync::Arc;

    use rappel_core::{
        Bundle, CapturedContent, ContentFingerprint, FormatRole, Kind, Representation,
    };

    use super::{text_capture, write_text};

    #[test]
    fn a_text_capture_is_kind_text_with_an_empty_bundle() {
        let content = text_capture("copied text".to_owned());
        assert_eq!(content.display_text(), "copied text");
        assert_eq!(content.kind(), Kind::Text);
        assert!(content.bundle().is_empty());
        assert_eq!(content.format_count(), 0);
        assert_eq!(content.file_count(), None);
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
