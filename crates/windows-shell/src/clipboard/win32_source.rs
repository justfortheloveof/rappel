//! The Win32 clipboard as one capture observation.
//!
//! The source holds the clipboard open from the moment it is created until it
//! is dropped, so the descriptors, the blocks and the sequence number it
//! reports all describe the same clipboard state. It only ever reads.

use std::sync::Arc;

use clipboard_win::raw;
use windows_sys::Win32::Foundation::{HANDLE, HGLOBAL};
use windows_sys::Win32::System::DataExchange::GetClipboardData;
use windows_sys::Win32::System::Memory::{GlobalFlags, GlobalLock, GlobalSize, GlobalUnlock};

use super::capture_policy::{self, ClipboardSource, Descriptor, MAX_REPRESENTATIONS, SizeState};
use super::win32_open::open_with_retry;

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
        open_with_retry().then_some(Self {
            _clipboard: ClipboardGuard,
        })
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
        let expected = descriptor.readable_size()?;
        let length = usize::try_from(expected).ok()?;
        let global = clipboard_global(descriptor.id)?;
        let lock = GlobalLockGuard::lock(global)?;
        if unsafe { GlobalSize(global) } as u64 != expected {
            return None;
        }
        let source = unsafe { lock.bytes(length) };
        let mut buffer = Arc::<[u8]>::new_uninit_slice(length);
        let destination = Arc::get_mut(&mut buffer)?;
        unsafe {
            std::ptr::copy_nonoverlapping(
                source.as_ptr(),
                destination.as_mut_ptr().cast::<u8>(),
                length,
            );
            Some(buffer.assume_init())
        }
    }

    fn sequence(&mut self) -> Option<u32> {
        raw::seq_num().map(|sequence| sequence.get())
    }
}

/// Locks a global memory handle and unlocks it on every exit path.
struct GlobalLockGuard {
    global: HGLOBAL,
    pointer: *mut u8,
}

impl GlobalLockGuard {
    /// Locks the handle, returning `None` when the lock fails.
    fn lock(global: HGLOBAL) -> Option<Self> {
        let pointer = unsafe { GlobalLock(global) } as *mut u8;
        if pointer.is_null() {
            return None;
        }
        Some(Self { global, pointer })
    }

    /// Borrows `length` bytes of the locked block.
    ///
    /// # Safety
    ///
    /// `length` must not exceed the locked block, and the borrow must not
    /// outlive the guard.
    unsafe fn bytes(&self, length: usize) -> &[u8] {
        unsafe { std::slice::from_raw_parts(self.pointer, length) }
    }
}

impl Drop for GlobalLockGuard {
    fn drop(&mut self) {
        let _ = unsafe { GlobalUnlock(self.global) };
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
    let Some(global) = clipboard_global(id) else {
        return SizeState::Unknown;
    };
    let size = unsafe { GlobalSize(global) } as u64;
    if size == 0 {
        return SizeState::Zero;
    }
    if GlobalLockGuard::lock(global).is_none() {
        return SizeState::Unknown;
    }
    SizeState::Known(size)
}

/// The clipboard's global memory handle for a format, when present and valid.
///
/// A denied handle is never queried, so its handle is never dereferenced.
fn clipboard_global(id: u32) -> Option<HGLOBAL> {
    if capture_policy::is_denied_handle(id) {
        return None;
    }
    let handle: HANDLE = unsafe { GetClipboardData(id) };
    if handle == 0 {
        return None;
    }
    let global = handle as HGLOBAL;
    if unsafe { GlobalFlags(global) } == GMEM_INVALID_HANDLE {
        return None;
    }
    Some(global)
}
