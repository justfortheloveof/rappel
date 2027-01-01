//! Raw clipboard fixture and readback for real Win32 clipboard tests.

use std::fmt::{self, Write};
use std::ptr;
use std::sync::atomic::{AtomicU32, Ordering};

use rappel_core::READ_CEILING;
use windows_sys::Win32::Foundation::{
    GetLastError, GlobalFree, HANDLE, HGLOBAL, NO_ERROR, SetLastError,
};
use windows_sys::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, EnumClipboardFormats, GetClipboardData,
    GetClipboardFormatNameW, GetClipboardSequenceNumber, OpenClipboard, RegisterClipboardFormatW,
    SetClipboardData,
};
use windows_sys::Win32::System::Memory::{
    GMEM_MOVEABLE, GlobalAlloc, GlobalFlags, GlobalLock, GlobalSize, GlobalUnlock,
};

const GMEM_INVALID_HANDLE: u32 = 0x8000;
const GMEM_LOCKCOUNT: u32 = 0x00FF;
const FIRST_REGISTERED_FORMAT: u32 = 0xC000;
const FORMAT_NAME_UNITS: usize = 1024;

const CF_BITMAP: u32 = 2;
const CF_METAFILEPICT: u32 = 3;
const CF_PALETTE: u32 = 9;
const CF_ENHMETAFILE: u32 = 14;
const CF_OWNERDISPLAY: u32 = 0x0080;
const CF_DSPTEXT: u32 = 0x0081;
const CF_DSPBITMAP: u32 = 0x0082;
const CF_DSPMETAFILEPICT: u32 = 0x0083;
const CF_DSPENHMETAFILE: u32 = 0x008E;
const CF_GDIOBJFIRST: u32 = 0x0300;
const CF_GDIOBJLAST: u32 = 0x03FF;

#[allow(dead_code)]
static NEXT_FORMAT_INDEX: AtomicU32 = AtomicU32::new(1);

/// A clipboard open that is always closed when the guard drops.
struct ClipboardGuard;

impl ClipboardGuard {
    fn open() -> Result<Self, String> {
        let opened = unsafe { OpenClipboard(0) };
        if opened == 0 {
            let error = unsafe { GetLastError() };
            return Err(format!("OpenClipboard failed (Win32 error {error})"));
        }
        Ok(Self)
    }
}

impl Drop for ClipboardGuard {
    fn drop(&mut self) {
        let _ = unsafe { CloseClipboard() };
    }
}

/// A global allocation that is freed unless ownership is transferred to the
/// clipboard.
struct ClipboardBlock(HGLOBAL);

impl ClipboardBlock {
    fn allocate(bytes: &[u8]) -> Result<Self, String> {
        let handle = unsafe { GlobalAlloc(GMEM_MOVEABLE, bytes.len()) };
        if handle.is_null() {
            let error = unsafe { GetLastError() };
            return Err(format!(
                "GlobalAlloc failed for {} bytes (Win32 error {error})",
                bytes.len()
            ));
        }
        Ok(Self(handle))
    }

    fn handle(&self) -> HGLOBAL {
        self.0
    }

    fn fill(&self, bytes: &[u8]) -> Result<(), String> {
        let pointer = unsafe { GlobalLock(self.0) };
        if pointer.is_null() {
            if bytes.is_empty() {
                return Ok(());
            }
            let error = unsafe { GetLastError() };
            return Err(format!(
                "GlobalLock failed for {} bytes (Win32 error {error})",
                bytes.len()
            ));
        }
        if !bytes.is_empty() {
            unsafe {
                ptr::copy_nonoverlapping(bytes.as_ptr(), pointer.cast::<u8>(), bytes.len());
            }
        }
        unlock_global(self.0).map_err(|error| format!("GlobalUnlock failed (Win32 error {error})"))
    }
}

impl Drop for ClipboardBlock {
    fn drop(&mut self) {
        if !self.0.is_null() {
            let _ = unsafe { GlobalFree(self.0) };
        }
    }
}

/// Independent fixture that writes and observes the real Windows clipboard.
pub(super) struct Fixture;

impl Fixture {
    /// Clears the clipboard through the fixture. The caller must hold the suite
    /// lock.
    pub(super) fn new() -> Self {
        let fixture = Self;
        fixture.clear();
        fixture
    }

    /// Opens the clipboard, empties it and closes it.
    pub(super) fn clear(&self) {
        if let Err(error) = self.try_clear() {
            panic!("could not clear clipboard: {error}");
        }
    }

    fn try_clear(&self) -> Result<(), String> {
        let _guard = ClipboardGuard::open()?;
        let cleared = unsafe { EmptyClipboard() };
        if cleared == 0 {
            let error = unsafe { GetLastError() };
            return Err(format!("EmptyClipboard failed (Win32 error {error})"));
        }
        Ok(())
    }

    /// Replaces the clipboard content with the given raw blocks.
    #[allow(dead_code)]
    pub(super) fn set_blocks(&self, blocks: &[(u32, Vec<u8>)]) -> Result<(), String> {
        let slices: Vec<(u32, &[u8])> = blocks
            .iter()
            .map(|(format_id, bytes)| (*format_id, bytes.as_slice()))
            .collect();
        self.set_block_slices(&slices)
    }

    /// Replaces the clipboard content with one raw block.
    pub(super) fn set_block(&self, format_id: u32, bytes: &[u8]) {
        if let Err(error) = self.set_block_slices(&[(format_id, bytes)]) {
            panic!("could not set clipboard format {format_id}: {error}");
        }
    }

    fn set_block_slices(&self, blocks: &[(u32, &[u8])]) -> Result<(), String> {
        let guard = ClipboardGuard::open()?;
        let cleared = unsafe { EmptyClipboard() };
        if cleared == 0 {
            let error = unsafe { GetLastError() };
            return Err(format!("EmptyClipboard failed (Win32 error {error})"));
        }
        for &(format_id, bytes) in blocks {
            set_clipboard_block(format_id, bytes)?;
        }
        drop(guard);
        Ok(())
    }

    /// Reads one non-denied clipboard block's raw bytes.
    pub(super) fn read_block(&self, format_id: u32) -> Option<Vec<u8>> {
        if is_denied_handle(format_id) {
            return None;
        }
        let _guard = ClipboardGuard::open().ok()?;
        let (global, _) = clipboard_global(format_id)?;
        let size = unsafe { GlobalSize(global) } as u64;
        if size == 0 || size > READ_CEILING {
            return None;
        }
        read_locked(global, size)
    }

    /// Reads the current clipboard sequence number.
    pub(super) fn sequence(&self) -> Option<u32> {
        current_sequence()
    }

    /// Opens the clipboard and records every enumerated format in order.
    pub(super) fn snapshot(&self) -> Snapshot {
        let _guard = ClipboardGuard::open()
            .unwrap_or_else(|error| panic!("could not open clipboard for snapshot: {error}"));
        let sequence = self.sequence();
        let mut formats = Vec::new();
        let mut current = 0;
        loop {
            let format_id = unsafe { EnumClipboardFormats(current) };
            if format_id == 0 {
                break;
            }
            formats.push(snapshot_format(format_id));
            current = format_id;
        }
        Snapshot { sequence, formats }
    }

    /// Registers a unique test format name and returns its format id.
    #[allow(dead_code)]
    pub(super) fn register_format(&self, slug: &str) -> u32 {
        register_format(slug)
    }
}

impl Default for Fixture {
    fn default() -> Self {
        Self::new()
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = self.try_clear();
    }
}

/// Registers a unique test format name and returns its format id.
#[allow(dead_code)]
pub(super) fn register_format(slug: &str) -> u32 {
    let index = NEXT_FORMAT_INDEX.fetch_add(1, Ordering::Relaxed);
    let name = format!("rappel.test.{slug}.{index}");
    let mut wide: Vec<u16> = name.encode_utf16().collect();
    wide.push(0);
    let format_id = unsafe { RegisterClipboardFormatW(wide.as_ptr()) };
    if format_id == 0 {
        panic!("could not register clipboard format {name}");
    }
    format_id
}

/// One enumerated format in a clipboard snapshot.
#[derive(Clone, PartialEq, Eq)]
pub(super) struct FormatSnapshot {
    pub(super) id: u32,
    pub(super) name: Option<String>,
    pub(super) size: Option<u64>,
    pub(super) lock_count: Option<u32>,
    pub(super) bytes: Option<Vec<u8>>,
    pub(super) denied: bool,
}

impl fmt::Debug for FormatSnapshot {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("FormatSnapshot")
            .field("id", &self.id)
            .field("name", &self.name)
            .field("size", &self.size)
            .field("lock_count", &self.lock_count)
            .field("denied", &self.denied)
            .field("bytes_len", &self.bytes.as_ref().map(Vec::len))
            .finish()
    }
}

/// One observation of the clipboard sequence and its enumerated formats.
#[derive(Clone, PartialEq, Eq)]
pub(super) struct Snapshot {
    pub(super) sequence: Option<u32>,
    pub(super) formats: Vec<FormatSnapshot>,
}

impl Snapshot {
    /// Formats the sequence and format metadata without payload bytes.
    pub(super) fn summary(&self) -> String {
        let mut summary = format!("sequence={:?} formats=[", self.sequence);
        for (index, format) in self.formats.iter().enumerate() {
            if index > 0 {
                summary.push_str(", ");
            }
            let bytes_len = format.bytes.as_ref().map(Vec::len);
            let _ = write!(
                summary,
                "{{id=0x{:04X} name={:?} size={:?} lock_count={:?} bytes_len={:?} denied={}}}",
                format.id, format.name, format.size, format.lock_count, bytes_len, format.denied
            );
        }
        summary.push(']');
        summary
    }
}

impl fmt::Debug for Snapshot {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("Snapshot")
            .field("sequence", &self.sequence)
            .field("formats", &self.formats)
            .finish()
    }
}

fn set_clipboard_block(format_id: u32, bytes: &[u8]) -> Result<(), String> {
    let block = ClipboardBlock::allocate(bytes)?;
    block.fill(bytes)?;
    let stored = unsafe { SetClipboardData(format_id, block.handle() as HANDLE) };
    if stored == 0 {
        let error = unsafe { GetLastError() };
        return Err(format!(
            "SetClipboardData failed for format {format_id} (Win32 error {error})"
        ));
    }
    std::mem::forget(block);
    Ok(())
}

fn snapshot_format(format_id: u32) -> FormatSnapshot {
    if is_denied_handle(format_id) {
        return FormatSnapshot {
            id: format_id,
            name: None,
            size: None,
            lock_count: None,
            bytes: None,
            denied: true,
        };
    }
    let name = format_name(format_id);
    let Some((global, flags)) = clipboard_global(format_id) else {
        return FormatSnapshot {
            id: format_id,
            name,
            size: None,
            lock_count: None,
            bytes: None,
            denied: false,
        };
    };
    let lock_count = Some(flags & GMEM_LOCKCOUNT);
    let size = unsafe { GlobalSize(global) } as u64;
    let bytes = if size == 0 || size > READ_CEILING {
        None
    } else {
        read_locked(global, size)
    };
    FormatSnapshot {
        id: format_id,
        name,
        size: Some(size),
        lock_count,
        bytes,
        denied: false,
    }
}

fn read_locked(global: HGLOBAL, size: u64) -> Option<Vec<u8>> {
    let length = usize::try_from(size).ok()?;
    let mut buffer = vec![0u8; length];
    let pointer = unsafe { GlobalLock(global) };
    if pointer.is_null() {
        return None;
    }
    unsafe {
        ptr::copy_nonoverlapping(pointer.cast::<u8>(), buffer.as_mut_ptr(), length);
    }
    if unlock_global(global).is_err() {
        return None;
    }
    Some(buffer)
}

fn unlock_global(global: HGLOBAL) -> Result<(), u32> {
    unsafe {
        SetLastError(NO_ERROR);
        if GlobalUnlock(global) != 0 {
            return Ok(());
        }
        let error = GetLastError();
        if error == NO_ERROR {
            Ok(())
        } else {
            Err(error)
        }
    }
}

fn clipboard_global(format_id: u32) -> Option<(HGLOBAL, u32)> {
    if is_denied_handle(format_id) {
        return None;
    }
    let handle: HANDLE = unsafe { GetClipboardData(format_id) };
    if handle == 0 {
        return None;
    }
    let global = handle as HGLOBAL;
    let flags = unsafe { GlobalFlags(global) };
    if flags == GMEM_INVALID_HANDLE {
        return None;
    }
    Some((global, flags))
}

fn format_name(format_id: u32) -> Option<String> {
    if format_id < FIRST_REGISTERED_FORMAT {
        return None;
    }
    let mut buffer = [0u16; FORMAT_NAME_UNITS];
    let length = unsafe {
        GetClipboardFormatNameW(format_id, buffer.as_mut_ptr(), FORMAT_NAME_UNITS as i32)
    };
    if length <= 0 {
        return None;
    }
    let length = (length as usize).min(buffer.len());
    let units = &buffer[..length];
    let end = units
        .iter()
        .position(|&unit| unit == 0)
        .unwrap_or(units.len());
    Some(String::from_utf16_lossy(&units[..end]))
}

fn current_sequence() -> Option<u32> {
    match unsafe { GetClipboardSequenceNumber() } {
        0 => None,
        sequence => Some(sequence),
    }
}

fn is_denied_handle(format_id: u32) -> bool {
    matches!(
        format_id,
        CF_BITMAP
            | CF_PALETTE
            | CF_ENHMETAFILE
            | CF_METAFILEPICT
            | CF_OWNERDISPLAY
            | CF_DSPTEXT
            | CF_DSPBITMAP
            | CF_DSPMETAFILEPICT
            | CF_DSPENHMETAFILE
    ) || (CF_GDIOBJFIRST..=CF_GDIOBJLAST).contains(&format_id)
}
