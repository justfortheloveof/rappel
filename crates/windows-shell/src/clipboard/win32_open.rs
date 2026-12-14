//! Shared bounded clipboard-open retry policy.
//!
//! Read observations and Restore writes acquire the clipboard through this
//! helper while keeping their own ports.

use std::thread;
use std::time::Duration;

use clipboard_win::raw;

/// How often the clipboard is reopened while another process holds it.
const OPEN_ATTEMPTS: usize = 8;

/// The pause between two clipboard open attempts.
const OPEN_BACKOFF: Duration = Duration::from_millis(20);

/// Opens the clipboard, retrying a bounded number of times while it is busy.
///
/// Returns `false` when every attempt fails; no clipboard is left open.
pub(crate) fn open_with_retry() -> bool {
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
