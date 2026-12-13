//! Windows clipboard threads: one listener for changes, one owner for reads and writes.

use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender, SyncSender};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use arboard::Clipboard;
use clipboard_win::monitor::{Monitor, Shutdown};
use clipboard_win::raw::seq_num;
use rappel_core::CapturedContent;

use crate::budget::SharedSizeBudget;
use crate::capture_policy::{ClipboardSource, capture_from};
use crate::echo::legacy::{EchoGuard, Observation, Sequence};
use crate::win32_source::Win32Source;
use crate::{ClipboardError, WakeSignal};

const WRITE_ATTEMPTS: usize = 3;
const WRITE_BACKOFF: Duration = Duration::from_millis(10);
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

/// Only this thread calls into `arboard`, reads the clipboard or samples its
/// sequence number; the monitor only posts changes.
fn run_owner(
    commands: Receiver<ClipboardCommand>,
    captures: Sender<CapturedContent>,
    budget: SharedSizeBudget,
    wake: WakeSignal,
    ready: SyncSender<Result<(), String>>,
) {
    let mut clipboard = match Clipboard::new() {
        Ok(clipboard) => clipboard,
        Err(err) => {
            let _ = ready.send(Err(err.to_string()));
            return;
        }
    };
    if ready.send(Ok(())).is_err() {
        return;
    }

    let mut guard = EchoGuard::new();
    while let Ok(command) = commands.recv() {
        match command {
            ClipboardCommand::Write(content) => write(&mut clipboard, &mut guard, content),
            ClipboardCommand::Changed => observe(&wake, &captures, &budget, &mut guard),
            ClipboardCommand::Stop => break,
        }
    }
}

fn write(clipboard: &mut Clipboard, guard: &mut EchoGuard, content: CapturedContent) {
    let text = content.display_text();
    let before = sequence();
    if set_text_with_retry(clipboard, text).is_err() {
        guard.write_failed();
        return;
    }
    let after = sequence();
    guard.write(text, before, after);
}

/// Reads the clipboard once for one change and queues the capture the guard
/// does not attribute to our own write.
///
/// The sequence number is sampled while the source still holds the clipboard
/// open, so it describes the same state as the blocks. The guard only
/// classifies: the queued capture is that one observation, never text taken
/// from the guard's verdict.
fn observe(
    wake: &WakeSignal,
    captures: &Sender<CapturedContent>,
    budget: &SharedSizeBudget,
    guard: &mut EchoGuard,
) {
    let Some(mut source) = Win32Source::open() else {
        return;
    };
    let captured = capture_from(&mut source, budget.load());
    let sequence = source.sequence();
    drop(source);

    let observed_text = captured
        .as_ref()
        .map(|content| content.display_text().to_owned());
    let verdict = guard.observe(observed_text, sequence);
    let Some(content) = captured else {
        return;
    };
    if matches!(verdict, Observation::Capture(_)) && captures.send(content).is_ok() {
        wake();
    }
}

fn set_text_with_retry(clipboard: &mut Clipboard, text: &str) -> Result<(), arboard::Error> {
    for attempt in 0..WRITE_ATTEMPTS {
        match clipboard.set_text(text) {
            Err(arboard::Error::ClipboardOccupied) if attempt + 1 < WRITE_ATTEMPTS => {
                thread::sleep(WRITE_BACKOFF);
            }
            result => return result,
        }
    }
    unreachable!()
}

fn sequence() -> Sequence {
    seq_num().map(|value| value.get())
}
