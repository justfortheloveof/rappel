//! Windows clipboard threads: one listener for changes, one owner for reads and writes.

use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender, SyncSender};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use clipboard_win::monitor::{Monitor, Shutdown};
use clipboard_win::raw;
use rappel_core::{CapturedContent, ContentFingerprint, Kind};

use crate::budget::SharedSizeBudget;
use crate::capture_policy::{ClipboardSource, capture_from};
use crate::diagnostics::digest_of;
use crate::echo::{EchoGuard, Sequence, Verdict};
use crate::restore::{ClipboardWrite, RestoreFailure, execute};
use crate::win32_source::Win32Source;
use crate::{ClipboardError, WakeSignal};

/// How often the clipboard is reopened while another process holds it.
const OPEN_ATTEMPTS: usize = 3;

/// The pause between two clipboard open attempts.
const OPEN_BACKOFF: Duration = Duration::from_millis(10);

/// How long a thread may take to report its startup.
const START_TIMEOUT: Duration = Duration::from_secs(5);

/// Commands from the UI and the listener, all handled by the clipboard owner.
enum ClipboardCommand {
    Write(CapturedContent),
    Changed,
    Stop,
}

/// The OS handles and threads behind the front-end in [`crate::WindowsShell`].
pub(crate) struct ClipboardAdapter {
    commands: Sender<ClipboardCommand>,
    captures: Receiver<CapturedContent>,
    shutdown: Option<Shutdown>,
    monitor: Option<JoinHandle<()>>,
    owner: Option<JoinHandle<()>>,
}

impl Drop for ClipboardAdapter {
    fn drop(&mut self) {
        let _ = self.commands.send(ClipboardCommand::Stop);
        self.shutdown.take();
        if let Some(owner) = self.owner.take() {
            let _ = owner.join();
        }
        if let Some(monitor) = self.monitor.take() {
            let _ = monitor.join();
        }
    }
}

impl ClipboardAdapter {
    pub(crate) fn start(
        wake: WakeSignal,
        budget: SharedSizeBudget,
    ) -> Result<Self, ClipboardError> {
        let (commands, command_rx) = mpsc::channel();
        let (capture_tx, captures) = mpsc::channel();

        let (monitor_ready_tx, monitor_ready_rx) = mpsc::sync_channel(1);
        let monitor_commands = commands.clone();
        let monitor = thread::Builder::new()
            .name("rappel-clipboard-monitor".to_owned())
            .spawn(move || run_monitor(monitor_commands, monitor_ready_tx))
            .map_err(|err| ClipboardError::Monitor(err.to_string()))?;

        let shutdown = match await_ready(&monitor_ready_rx, ClipboardError::Monitor)? {
            Ok(shutdown) => shutdown,
            Err(message) => return Err(ClipboardError::Monitor(message)),
        };

        let (owner_ready_tx, owner_ready_rx) = mpsc::sync_channel(1);
        let owner = thread::Builder::new()
            .name("rappel-clipboard-owner".to_owned())
            .spawn(move || run_owner(command_rx, capture_tx, budget, wake, owner_ready_tx))
            .map_err(|err| ClipboardError::Clipboard(err.to_string()))?;

        match await_ready(&owner_ready_rx, ClipboardError::Clipboard)? {
            Ok(()) => {}
            Err(message) => return Err(ClipboardError::Clipboard(message)),
        }

        Ok(Self {
            commands,
            captures,
            shutdown: Some(shutdown),
            monitor: Some(monitor),
            owner: Some(owner),
        })
    }

    pub(crate) fn write(&self, content: CapturedContent) -> Result<(), ClipboardError> {
        self.commands
            .send(ClipboardCommand::Write(content))
            .map_err(|_| ClipboardError::Stopped)
    }

    pub(crate) fn try_take_capture(&mut self) -> Option<CapturedContent> {
        self.captures.try_recv().ok()
    }
}

/// Waits for a startup report without waiting forever on a panicked thread.
fn await_ready<T>(
    ready: &Receiver<Result<T, String>>,
    map: fn(String) -> ClipboardError,
) -> Result<Result<T, String>, ClipboardError> {
    match ready.recv_timeout(START_TIMEOUT) {
        Ok(report) => Ok(report),
        Err(RecvTimeoutError::Timeout) => Err(map("startup timed out".to_owned())),
        Err(RecvTimeoutError::Disconnected) => Err(map("startup thread exited".to_owned())),
    }
}

/// `Monitor` is created here and never moved: its window belongs to this thread.
fn run_monitor(commands: Sender<ClipboardCommand>, ready: SyncSender<Result<Shutdown, String>>) {
    let mut monitor = match Monitor::new() {
        Ok(monitor) => monitor,
        Err(err) => {
            let _ = ready.send(Err(err.to_string()));
            return;
        }
    };

    let shutdown = monitor.shutdown_channel();
    if ready.send(Ok(shutdown)).is_err() {
        return;
    }

    loop {
        match monitor.recv() {
            Ok(true) => {
                if commands.send(ClipboardCommand::Changed).is_err() {
                    break;
                }
            }
            Ok(false) => break,
            Err(_) => break,
        }
    }
}

/// Only this thread calls into the clipboard, reads or writes it and samples its
/// sequence number; the monitor only posts changes.
fn run_owner(
    commands: Receiver<ClipboardCommand>,
    captures: Sender<CapturedContent>,
    budget: SharedSizeBudget,
    wake: WakeSignal,
    ready: SyncSender<Result<(), String>>,
) {
    if ready.send(Ok(())).is_err() {
        return;
    }

    let mut guard = EchoGuard::new();
    while let Ok(command) = commands.recv() {
        match command {
            ClipboardCommand::Write(content) => restore(&mut guard, content),
            ClipboardCommand::Changed => observe(&wake, &captures, &budget, &mut guard),
            ClipboardCommand::Stop => break,
        }
    }
}

/// Replaces the clipboard with one capture's retained Representations.
///
/// The executor reports each failed clipboard call, and every failure becomes
/// one content-free ERROR here: a restore that half-succeeded is not surfaced to
/// the user, so the log is the only trace it leaves.
fn restore(guard: &mut EchoGuard, content: CapturedContent) {
    for failure in execute(&content, guard, &mut RawClipboard) {
        match failure {
            RestoreFailure::Open => {
                tracing::error!("clipboard restore could not open the clipboard");
            }
            RestoreFailure::Empty => {
                tracing::error!("clipboard restore could not empty the clipboard");
            }
            RestoreFailure::Set(format_id) => {
                // A native format id names the failed write, never its bytes.
                tracing::error!(
                    format_id = format_id,
                    "clipboard restore could not write a clipboard format"
                );
            }
            RestoreFailure::Close => {
                tracing::error!("clipboard restore could not close the clipboard");
            }
        }
    }
}

/// Reads the clipboard once for one change and queues the capture the guard
/// does not attribute to our own write.
///
/// The sequence number is sampled while the source still holds the clipboard
/// open, so it describes the same state as the blocks. The guard only
/// classifies: the queued capture is that one observation, never anything taken
/// from the guard's verdict.
fn observe(
    wake: &WakeSignal,
    captures: &Sender<CapturedContent>,
    budget: &SharedSizeBudget,
    guard: &mut EchoGuard,
) {
    let Some(mut source) = Win32Source::open() else {
        tracing::error!(
            captured = false,
            "diagnostic capture: the clipboard could not be opened"
        );
        return;
    };
    let captured = capture_from(&mut source, budget.load());
    let sequence = source.sequence();
    drop(source);

    let verdict = guard.observe(sequence, captured.as_ref());
    // Diagnostic instrumentation: the snapshot is taken before the capture is
    // moved to the UI, and only when an ERROR event would actually be written.
    let diagnostics = tracing::enabled!(tracing::Level::ERROR);
    let snapshot = if diagnostics {
        captured.as_ref().map(CaptureSnapshot::of)
    } else {
        None
    };
    let queued = match captured {
        Some(content) => matches!(verdict, Verdict::Accept) && captures.send(content).is_ok(),
        None => false,
    };
    if queued {
        wake();
    }
    if !diagnostics {
        return;
    }
    match &snapshot {
        Some(snapshot) => tracing::error!(
            sequence = ?sequence,
            captured = true,
            verdict = ?verdict,
            queued = queued,
            kind = ?snapshot.kind,
            display_chars = snapshot.display_chars,
            file_count = ?snapshot.file_count,
            format_count = snapshot.format_count,
            held_bytes = snapshot.held_bytes,
            fingerprint = ?snapshot.fingerprint,
            "diagnostic capture: change observed"
        ),
        None => tracing::error!(
            sequence = ?sequence,
            captured = false,
            verdict = ?verdict,
            queued = queued,
            "diagnostic capture: change observed"
        ),
    }
    if let Some(snapshot) = &snapshot {
        for representation in &snapshot.representations {
            tracing::error!(
                format_id = representation.format_id,
                label = %representation.label,
                size = ?representation.size,
                retained = representation.retained,
                digest = representation.digest.as_deref().unwrap_or("none"),
                "diagnostic capture: representation"
            );
        }
    }
}

/// One capture's content-free measurements, taken before the capture is handed
/// to the UI: scalars, format labels and format digests only, never Display text
/// or block bytes.
struct CaptureSnapshot {
    kind: Kind,
    display_chars: usize,
    file_count: Option<usize>,
    format_count: usize,
    held_bytes: usize,
    fingerprint: ContentFingerprint,
    representations: Vec<RepresentationSnapshot>,
}

impl CaptureSnapshot {
    /// Measures one capture without borrowing or copying its block bytes.
    fn of(content: &CapturedContent) -> Self {
        Self {
            kind: content.kind(),
            display_chars: content.display_text().chars().count(),
            file_count: content.file_count(),
            format_count: content.format_count(),
            held_bytes: held_bytes_of(content),
            fingerprint: content.fingerprint(),
            representations: content
                .bundle()
                .iter()
                .map(|representation| RepresentationSnapshot {
                    format_id: representation.format_id(),
                    label: representation.label().to_owned(),
                    size: representation.size(),
                    retained: representation.is_retained(),
                    digest: representation.bytes().map(|bytes| digest_of(bytes)),
                })
                .collect(),
        }
    }
}

/// One recorded Representation's content-free measurements: its identity, its
/// label, its size, whether its block was held, and a digest of that block when
/// it was.
struct RepresentationSnapshot {
    format_id: u32,
    label: String,
    size: Option<u64>,
    retained: bool,
    /// The digest of the retained block, present exactly when `retained` is
    /// true; `None` when no block was retained.
    digest: Option<String>,
}

/// The held size an Entry built from this capture is charged for, mirroring
/// `Entry::byte_len`: its Display text, every recorded Representation's label
/// and every retained block.
fn held_bytes_of(content: &CapturedContent) -> usize {
    let text_bytes = content.display_text().len();
    let bundle_bytes = content
        .bundle()
        .iter()
        .map(|representation| {
            representation.label().len() + representation.bytes().map_or(0, |bytes| bytes.len())
        })
        .sum::<usize>();
    text_bytes + bundle_bytes
}

/// The clipboard as the restore executor writes through, on the owner thread.
///
/// Each call is one raw Win32 call: the block's memory belongs to the clipboard
/// after a successful set, so nothing is freed here.
struct RawClipboard;

impl ClipboardWrite for RawClipboard {
    /// Opens the clipboard, backing off while another process holds it.
    fn open(&mut self) -> bool {
        for attempt in 0..OPEN_ATTEMPTS {
            if raw::open().is_ok() {
                return true;
            }
            if attempt + 1 < OPEN_ATTEMPTS {
                thread::sleep(OPEN_BACKOFF);
            }
        }
        false
    }

    fn empty(&mut self) -> bool {
        raw::empty().is_ok()
    }

    fn set(&mut self, format_id: u32, bytes: &[u8]) -> bool {
        raw::set_without_clear(format_id, bytes).is_ok()
    }

    fn sequence(&mut self) -> Sequence {
        raw::seq_num().map(|value| value.get())
    }

    fn close(&mut self) -> bool {
        raw::close().is_ok()
    }
}
