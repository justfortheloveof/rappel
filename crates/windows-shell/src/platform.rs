//! Windows clipboard threads: one listener for changes, one owner for reads and writes.

use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender, SyncSender};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use arboard::Clipboard;
use clipboard_win::monitor::{Monitor, Shutdown};
use clipboard_win::raw::seq_num;

use crate::echo::{EchoGuard, Observation, Sequence};
use crate::{ClipboardCapture, ClipboardError, ClipboardWriteRequest, Clock, WakeSignal};

const READ_ATTEMPTS: usize = 8;
const READ_BACKOFF: Duration = Duration::from_millis(20);
const WRITE_ATTEMPTS: usize = 3;
const WRITE_BACKOFF: Duration = Duration::from_millis(10);
const START_TIMEOUT: Duration = Duration::from_secs(5);

/// Commands from the UI and the listener, all handled by the clipboard owner.
enum ClipboardCommand {
    Write(ClipboardWriteRequest),
    Changed,
    Stop,
}

/// The OS handles and threads behind the front-end in [`crate::WindowsShell`].
pub(crate) struct ClipboardAdapter {
    commands: Sender<ClipboardCommand>,
    captures: Receiver<ClipboardCapture>,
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
    pub(crate) fn start(clock: Clock, wake: WakeSignal) -> Result<Self, ClipboardError> {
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
            .spawn(move || run_owner(command_rx, capture_tx, clock, wake, owner_ready_tx))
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

    pub(crate) fn write(&self, request: ClipboardWriteRequest) -> Result<(), ClipboardError> {
        self.commands
            .send(ClipboardCommand::Write(request))
            .map_err(|_| ClipboardError::Stopped)
    }

    pub(crate) fn try_take_capture(&mut self) -> Option<ClipboardCapture> {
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

/// Only this thread calls into `arboard` or reads the clipboard sequence number.
fn run_owner(
    commands: Receiver<ClipboardCommand>,
    captures: Sender<ClipboardCapture>,
    clock: Clock,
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
            ClipboardCommand::Write(request) => write(&mut clipboard, &mut guard, request),
            ClipboardCommand::Changed => {
                observe(&mut clipboard, &clock, &wake, &captures, &mut guard)
            }
            ClipboardCommand::Stop => break,
        }
    }
}

fn write(clipboard: &mut Clipboard, guard: &mut EchoGuard, request: ClipboardWriteRequest) {
    let before = sequence();
    if set_text_with_retry(clipboard, &request.text).is_err() {
        guard.write_failed(request.kind);
        return;
    }
    let after = sequence();
    guard.write(request.kind, &request.text, before, after);
}

fn observe(
    clipboard: &mut Clipboard,
    clock: &Clock,
    wake: &WakeSignal,
    captures: &Sender<ClipboardCapture>,
    guard: &mut EchoGuard,
) {
    let text = read_text_with_retry(clipboard);
    let sequence = sequence();
    match guard.observe(text, sequence) {
        Observation::Echo | Observation::Ignored => {}
        Observation::Capture(text) => {
            let capture = ClipboardCapture {
                text,
                recency: (clock)(),
            };
            if captures.send(capture).is_ok() {
                wake();
            }
        }
    }
}

/// `WM_CLIPBOARDUPDATE` is posted, so a read can lose a race with the writer.
fn read_text_with_retry(clipboard: &mut Clipboard) -> Option<String> {
    for attempt in 0..READ_ATTEMPTS {
        match clipboard.get_text() {
            Ok(text) => return Some(text),
            Err(arboard::Error::ClipboardOccupied) if attempt + 1 < READ_ATTEMPTS => {
                thread::sleep(READ_BACKOFF);
            }
            // Non-text content is skipped without ever changing the clipboard.
            Err(_) => return None,
        }
    }
    None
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
