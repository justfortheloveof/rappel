//! Win32 clipboard ports and wiring.
//!
//! Thread supervision lives in the platform-independent supervisor; this
//! module supplies only the Win32 monitor, observer, writer and decoder.

use clipboard_win::monitor::{Monitor, Shutdown};
use clipboard_win::raw;
use rappel_core::{ShellError, WakeSignal};

use super::budget::SharedSizeBudget;
use super::echo::Sequence;
use super::owner::ClipboardObserver;
use super::restore::ClipboardWrite;
use super::supervisor::{
    ClipboardAdapter as SupervisedClipboardAdapter, ClipboardMonitor, ClipboardMonitorPort,
    ClipboardStart, MonitorSignal, MonitorStop, OwnerPorts,
};
use super::timings::Timings;
use super::win32_decoder::Win32TextDecoder;
use super::win32_open::open_with_retry;
use super::win32_source::Win32Source;

pub(crate) struct Win32MonitorPort;

impl ClipboardMonitorPort for Win32MonitorPort {
    type Monitor = Win32Monitor;

    fn create(&mut self) -> Result<Win32Monitor, String> {
        Monitor::new()
            .map(Win32Monitor)
            .map_err(|err| err.to_string())
    }
}

pub(crate) struct Win32Monitor(Monitor);

impl ClipboardMonitor for Win32Monitor {
    type Stop = Win32MonitorStop;

    fn stop_handle(&self) -> Win32MonitorStop {
        Win32MonitorStop(self.0.shutdown_channel())
    }

    fn next(&mut self) -> Result<MonitorSignal, String> {
        self.0
            .recv()
            .map(|changed| {
                if changed {
                    MonitorSignal::Changed
                } else {
                    MonitorSignal::Stopped
                }
            })
            .map_err(|err| err.to_string())
    }
}

pub(crate) struct Win32MonitorStop(Shutdown);

impl MonitorStop for Win32MonitorStop {
    fn stop(self) {
        drop(self.0);
    }
}

pub(crate) type ClipboardAdapter = SupervisedClipboardAdapter<Win32MonitorPort>;

pub(crate) fn start(
    wake: WakeSignal,
    budget: SharedSizeBudget,
) -> Result<ClipboardAdapter, ShellError> {
    ClipboardAdapter::start_with(
        ClipboardStart {
            wake,
            budget,
            timings: Timings::default(),
            initial_sequence: current_sequence(),
        },
        Win32MonitorPort,
        OwnerPorts::new(Win32Observer, Win32TextDecoder, RawClipboard),
    )
}

/// Reads the clipboard sequence once for startup and self-write tracking.
fn current_sequence() -> Sequence {
    raw::seq_num().map(|sequence| sequence.get())
}

/// Opens read observations through the Win32 clipboard port.
pub(super) struct Win32Observer;

impl ClipboardObserver for Win32Observer {
    type Source = Win32Source;

    fn open(&mut self) -> Option<Win32Source> {
        Win32Source::open()
    }
}

/// The clipboard as the restore executor writes through, on the owner thread.
///
/// Each call is one raw Win32 call: the block's memory belongs to the clipboard
/// after a successful set, so nothing is freed here.
pub(super) struct RawClipboard;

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
        current_sequence()
    }

    fn close(&mut self) -> bool {
        raw::close().is_ok()
    }
}
