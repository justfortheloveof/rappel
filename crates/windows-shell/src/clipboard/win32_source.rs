//! The Win32 clipboard as one capture observation.
//!
//! The source holds the clipboard open from the moment it is created until it
//! is dropped, so the descriptors, the blocks and the sequence number it
//! reports all describe the same clipboard state. It only ever reads.

use std::sync::Arc;
use std::thread;
use std::time::Duration;

use clipboard_win::raw;
use windows_sys::Win32::Foundation::{HANDLE, HGLOBAL};
use windows_sys::Win32::System::DataExchange::GetClipboardData;
use windows_sys::Win32::System::Memory::{GlobalFlags, GlobalLock, GlobalSize, GlobalUnlock};

use super::capture_policy::{self, ClipboardSource, Descriptor, MAX_REPRESENTATIONS, SizeState};

/// How often the clipboard is reopened while another process holds it.
const OPEN_ATTEMPTS: usize = 8;

/// The pause between two clipboard open attempts.
const OPEN_BACKOFF: Duration = Duration::from_millis(20);

/// The first clipboard id the platform assigns to a registered format.
const FIRST_REGISTERED_FORMAT: u32 = 0xC000;

/// The `GlobalFlags` result for an invalid or non-global handle.
const GMEM_INVALID_HANDLE: u32 = 0x8000;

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
        raw::EnumFormats::new()
            .take(MAX_REPRESENTATIONS)
            .map(descriptor)
            .collect()
    }

    fn read(&mut self, descriptor: &Descriptor) -> Option<Arc<[u8]>> {
        let length = descriptor.readable_size()?;
        let mut block = Vec::with_capacity(length as usize);
        raw::get_vec(descriptor.id, &mut block).ok()?;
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
        size: probe_size(id),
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

/// The block's byte length as an explicit size state.
///
/// A denied handle is never queried, so its handle is never dereferenced.
/// `GetClipboardData` rejects an absent or failed format, `GlobalFlags` rejects
/// a non-global handle, and a present zero-length block is classified before
/// locking because `GlobalLock` refuses an empty block.
fn probe_size(id: u32) -> SizeState {
    if capture_policy::is_denied_handle(id) {
        return SizeState::Unknown;
    }
    let handle: HANDLE = unsafe { GetClipboardData(id) };
    if handle == 0 {
        return SizeState::Unknown;
    }
    let global = handle as HGLOBAL;
    let flags = unsafe { GlobalFlags(global) };
    if flags == GMEM_INVALID_HANDLE {
        return SizeState::Unknown;
    }
    let size = unsafe { GlobalSize(global) } as u64;
    if size == 0 {
        return SizeState::Zero;
    }
    if unsafe { GlobalLock(global) }.is_null() {
        return SizeState::Unknown;
    }
    unsafe {
        GlobalUnlock(global);
    }
    SizeState::Known(size)
}
