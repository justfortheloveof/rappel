//! The Win32 clipboard as one capture observation.
//!
//! The source holds the clipboard open from the moment it is created until it
//! is dropped, so the descriptors, the blocks and the sequence number it
//! reports all describe the same clipboard state. It only ever reads.

use std::sync::Arc;
use std::thread;
use std::time::Duration;

use clipboard_win::raw;

use crate::capture_policy::{self, ClipboardSource, Descriptor, READ_CEILING};

/// How often the clipboard is reopened while another process holds it.
const OPEN_ATTEMPTS: usize = 8;

/// The pause between two clipboard open attempts.
const OPEN_BACKOFF: Duration = Duration::from_millis(20);

/// The first clipboard id the platform assigns to a registered format.
const FIRST_REGISTERED_FORMAT: u32 = 0xC000;

/// The clipboard, held open for the lifetime of one capture observation.
pub(crate) struct Win32Source {
    /// Never read: it is here so that dropping the source closes the clipboard
    /// on every exit path, early returns included.
    _clipboard: ClipboardGuard,
}

/// Closes the clipboard when the source that opened it is dropped.
struct ClipboardGuard;

impl Drop for ClipboardGuard {
    fn drop(&mut self) {
        let _ = raw::close();
    }
}

impl Win32Source {
    /// Opens the clipboard for one observation, backing off while it is busy.
    ///
    /// Returns `None` when every attempt fails, and no clipboard is left open.
    // Nothing constructs a source yet; the capture assembly is wired later.
    #[allow(dead_code)]
    pub(crate) fn open() -> Option<Self> {
        for attempt in 0..OPEN_ATTEMPTS {
            if raw::open().is_ok() {
                return Some(Self {
                    _clipboard: ClipboardGuard,
                });
            }
            if attempt + 1 < OPEN_ATTEMPTS {
                thread::sleep(OPEN_BACKOFF);
            }
        }
        None
    }
}

impl ClipboardSource for Win32Source {
    fn descriptors(&mut self) -> Vec<Descriptor> {
        raw::EnumFormats::new().map(descriptor).collect()
    }

    fn read(&mut self, id: u32) -> Option<Arc<[u8]>> {
        if capture_policy::is_denied_handle(id) {
            return None;
        }
        let length = raw::size(id)?.get();
        if length as u64 > READ_CEILING {
            return None;
        }
        let mut block = Vec::with_capacity(length);
        raw::get_vec(id, &mut block).ok()?;
        Some(Arc::from(block))
    }

    fn sequence(&mut self) -> Option<u32> {
        raw::seq_num().map(|sequence| sequence.get())
    }
}

/// One enumerated format as the policy sees it.
fn descriptor(id: u32) -> Descriptor {
    Descriptor {
        id,
        name: registered_name(id),
        size: reported_size(id),
    }
}

/// A registered format's runtime name.
///
/// A predefined id has no runtime name, so it is left unnamed for the policy's
/// fixed label table.
fn registered_name(id: u32) -> Option<String> {
    if id < FIRST_REGISTERED_FORMAT {
        return None;
    }
    raw::format_name_big(id)
}

/// The block's byte length, which a handle-backed format never reports.
///
/// A denied handle is not even queried, so its handle is never dereferenced.
fn reported_size(id: u32) -> Option<u64> {
    if capture_policy::is_denied_handle(id) {
        return None;
    }
    raw::size(id).map(|length| length.get() as u64)
}
