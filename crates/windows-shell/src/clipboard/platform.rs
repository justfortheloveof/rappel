//! Windows clipboard threads: one monitor for OS notifications, one owner for
//! reads and writes.

use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender, SyncSender};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use clipboard_win::monitor::{Monitor, Shutdown};
use clipboard_win::raw;
use rappel_core::{CapturedContent, RestoreOutcome, ShellError, WakeSignal};

use super::budget::SharedSizeBudget;
use super::echo::Sequence;
use super::mailbox::Mailbox;
use super::owner::{ClipboardObserver, Owner, OwnerOutputs};
use super::restore::{ClipboardWrite, RestoreFailure};
use super::win32_decoder::Win32TextDecoder;
use super::win32_open::open_with_retry;
use super::win32_source::Win32Source;

/// How long a thread may take to report its startup.
const START_TIMEOUT: Duration = Duration::from_secs(5);

/// The OS handles and threads behind the front-end in [`crate::WindowsShell`].
pub(crate) struct ClipboardAdapter {
    mailbox: Mailbox,
    captures: Receiver<CapturedContent>,
    outcomes: Receiver<RestoreOutcome>,
    shutdown: Option<Shutdown>,
    monitor: Option<JoinHandle<()>>,
    owner: Option<JoinHandle<()>>,
}

impl Drop for ClipboardAdapter {
    fn drop(&mut self) {
        self.mailbox.stop();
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
    pub(crate) fn start(wake: WakeSignal, budget: SharedSizeBudget) -> Result<Self, ShellError> {
        let mailbox = Mailbox::new();
        let (capture_tx, captures) = mpsc::channel();
        let (outcome_tx, outcomes) = mpsc::channel();

        let (monitor_ready_tx, monitor_ready_rx) = mpsc::sync_channel(1);
        let monitor_mailbox = mailbox.clone();
        let monitor = thread::Builder::new()
            .name("rappel-clipboard-monitor".to_owned())
            .spawn(move || run_monitor(monitor_mailbox, monitor_ready_tx))
            .map_err(|err| ShellError::Monitor(err.to_string()))?;

        let shutdown = match await_ready(&monitor_ready_rx, ShellError::Monitor)? {
            Ok(shutdown) => shutdown,
            Err(message) => return Err(ShellError::Monitor(message)),
        };

        let (owner_ready_tx, owner_ready_rx) = mpsc::sync_channel(1);
        let owner_mailbox = mailbox.clone();
        let owner = thread::Builder::new()
            .name("rappel-clipboard-owner".to_owned())
            .spawn(move || {
                run_owner(
                    owner_mailbox,
                    capture_tx,
                    outcome_tx,
                    budget,
                    wake,
                    owner_ready_tx,
                )
            })
            .map_err(|err| ShellError::Write(err.to_string()))?;

        match await_ready(&owner_ready_rx, ShellError::Write)? {
            Ok(()) => {}
            Err(message) => return Err(ShellError::Write(message)),
        }

        Ok(Self {
            mailbox,
            captures,
            outcomes,
            shutdown: Some(shutdown),
            monitor: Some(monitor),
            owner: Some(owner),
        })
    }

    pub(crate) fn write(&self, content: CapturedContent) -> Result<(), ShellError> {
        self.mailbox.write(content)
    }

    pub(crate) fn try_take_capture(&mut self) -> Option<CapturedContent> {
        self.captures.try_recv().ok()
    }

    pub(crate) fn try_take_restore_outcome(&mut self) -> Option<RestoreOutcome> {
        self.outcomes.try_recv().ok()
    }
}

/// Waits for a startup report without waiting forever on a panicked thread.
fn await_ready<T>(
    ready: &Receiver<Result<T, String>>,
    map: fn(String) -> ShellError,
) -> Result<Result<T, String>, ShellError> {
    match ready.recv_timeout(START_TIMEOUT) {
        Ok(report) => Ok(report),
        Err(RecvTimeoutError::Timeout) => Err(map("startup timed out".to_owned())),
        Err(RecvTimeoutError::Disconnected) => Err(map("startup thread exited".to_owned())),
    }
}

/// `Monitor` is created here and never moved: its window belongs to this thread.
fn run_monitor(mailbox: Mailbox, ready: SyncSender<Result<Shutdown, String>>) {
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
            Ok(true) => mailbox.request_change(),
            Ok(false) => break,
            Err(_) => break,
        }
    }
}

/// Only this thread calls into the clipboard, reads or writes it and samples its
/// sequence number; the monitor only raises the mailbox change flag.
fn run_owner(
    mailbox: Mailbox,
    captures: Sender<CapturedContent>,
    outcomes: Sender<RestoreOutcome>,
    budget: SharedSizeBudget,
    wake: WakeSignal,
    ready: SyncSender<Result<(), String>>,
) {
    let _lease = mailbox.acquire_owner();
    if ready.send(Ok(())).is_err() {
        return;
    }

    let outputs = ChannelOutputs {
        captures,
        outcomes,
        wake,
    };
    let owner = Owner::new(
        mailbox,
        budget,
        Win32Observer,
        Win32TextDecoder,
        RawClipboard,
        outputs,
    );
    owner.run();
}

/// Opens read observations through the Win32 clipboard port.
struct Win32Observer;

impl ClipboardObserver for Win32Observer {
    type Source = Win32Source;

    fn open(&mut self) -> Option<Win32Source> {
        Win32Source::open()
    }
}

/// Sends captures and outcomes to polling receivers, logs failures content-free
/// and wakes the UI only after the corresponding queue accepted the item.
struct ChannelOutputs {
    captures: Sender<CapturedContent>,
    outcomes: Sender<RestoreOutcome>,
    wake: WakeSignal,
}

impl OwnerOutputs for ChannelOutputs {
    fn log_restore_failure(&mut self, failure: RestoreFailure) {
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

    fn queue_capture(&mut self, content: CapturedContent) -> bool {
        self.captures.send(content).is_ok()
    }

    fn queue_outcome(&mut self, outcome: RestoreOutcome) -> bool {
        self.outcomes.send(outcome).is_ok()
    }

    fn wake(&mut self) {
        (self.wake)();
    }
}

/// The clipboard as the restore executor writes through, on the owner thread.
///
/// Each call is one raw Win32 call: the block's memory belongs to the clipboard
/// after a successful set, so nothing is freed here.
struct RawClipboard;

impl ClipboardWrite for RawClipboard {
    /// Opens the clipboard, backing off while another process holds it.
    fn open(&mut self) -> bool {
        open_with_retry()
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

#[cfg(test)]
mod tests {
    use std::sync::mpsc;

    use rappel_core::ShellError;

    use super::await_ready;

    #[test]
    fn a_disconnected_monitor_readiness_channel_maps_to_monitor() {
        let (sender, receiver) = mpsc::sync_channel::<Result<(), String>>(1);
        drop(sender);

        assert_eq!(
            await_ready(&receiver, ShellError::Monitor),
            Err(ShellError::Monitor("startup thread exited".to_owned()))
        );
    }

    #[test]
    fn a_disconnected_write_readiness_channel_maps_to_write() {
        let (sender, receiver) = mpsc::sync_channel::<Result<(), String>>(1);
        drop(sender);

        assert_eq!(
            await_ready(&receiver, ShellError::Write),
            Err(ShellError::Write("startup thread exited".to_owned()))
        );
    }

    #[test]
    fn a_ready_report_passes_through() {
        let (sender, receiver) = mpsc::sync_channel::<Result<(), String>>(1);
        sender.send(Ok(())).unwrap();

        assert_eq!(await_ready(&receiver, ShellError::Write), Ok(Ok(())));
    }

    #[test]
    fn a_reported_thread_error_passes_through() {
        let (sender, receiver) = mpsc::sync_channel::<Result<(), String>>(1);
        sender.send(Err("monitor unavailable".to_owned())).unwrap();

        assert_eq!(
            await_ready(&receiver, ShellError::Monitor),
            Ok(Err("monitor unavailable".to_owned()))
        );
    }
}
