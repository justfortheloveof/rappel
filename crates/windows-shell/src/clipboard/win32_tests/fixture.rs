//! Raw clipboard fixture and readback for real Win32 clipboard tests.

use std::fmt::{self, Write};
use std::ptr;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::mpsc;
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::thread;
use std::time::{Duration, Instant};

use rappel_core::READ_CEILING;
use windows_sys::Win32::Foundation::{
    BOOL, ERROR_ACCESS_DENIED, GetLastError, GlobalFree, HANDLE, HGLOBAL, HWND, LPARAM, LRESULT,
    NO_ERROR, SetLastError, WPARAM,
};
use windows_sys::Win32::Globalization::{
    CP_ACP, CP_OEMCP, GetACP, GetOEMCP, MultiByteToWideChar, WideCharToMultiByte,
};
use windows_sys::Win32::Graphics::Gdi::{
    CreateBitmap, CreatePalette, DeleteObject, HGDIOBJ, LOGPALETTE, PALETTEENTRY,
};
use windows_sys::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, EnumClipboardFormats, GetClipboardData,
    GetClipboardFormatNameW, GetClipboardSequenceNumber, OpenClipboard, RegisterClipboardFormatW,
    SetClipboardData,
};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::System::Memory::{
    GMEM_MOVEABLE, GlobalAlloc, GlobalFlags, GlobalLock, GlobalSize, GlobalUnlock,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetMessageW, HWND_MESSAGE,
    MSG, PostMessageW, PostQuitMessage, RegisterClassExW, TranslateMessage, UnregisterClassW,
    WM_CLOSE, WM_DESTROY, WNDCLASSEXW,
};

use super::super::clock::wait_until;
use super::{CF_LOCALE, CF_OEMTEXT, CF_TEXT, CF_UNICODETEXT};

const GMEM_INVALID_HANDLE: u32 = 0x8000;
const GMEM_LOCKCOUNT: u32 = 0x00FF;
const FIRST_REGISTERED_FORMAT: u32 = 0xC000;
const FORMAT_NAME_UNITS: usize = 1024;
const BLOCK_PATTERN_PERIOD: usize = 64;
const BLOCK_PATTERN_CHUNK: usize = 4096;
const BRIEF_SUMMARY_EDGE_FORMATS: usize = 3;

/// The smallest Size budget, one MiB.
pub(super) const MIN_SIZE_BUDGET_BYTES: u64 = 1_048_576;
/// A block one byte larger than the smallest Size budget.
pub(super) const LARGE_BLOCK_LEN: usize = MIN_SIZE_BUDGET_BYTES as usize + 1;
/// A block one byte larger than the Read ceiling.
pub(super) const OVER_READ_CEILING_LEN: usize = READ_CEILING as usize + 1;

const DROPFILES_HEADER_LEN: usize = 20;
const DROPFILES_PFILES_OFFSET: usize = 0;
const DROPFILES_FWIDE_OFFSET: usize = 16;

const BITMAPINFOHEADER_SIZE: u32 = 40;
const BITMAPV5HEADER_SIZE: u32 = 124;
const BI_RGB: u32 = 0;
const BI_BITFIELDS: u32 = 3;
const LCS_SRGB: u32 = 0x7352_4742;
const LCS_GM_IMAGES: u32 = 4;
const DIB_24BPP: u16 = 24;
const DIB_32BPP: u16 = 32;
const DIB_PLANES: u16 = 1;
const DIB_PIXELS_PER_METER: i32 = 2835;

const FIXTURE_BITMAP_WIDTH: i32 = 2;
const FIXTURE_BITMAP_HEIGHT: i32 = 2;
const FIXTURE_BITMAP_PLANES: u32 = 1;
const FIXTURE_BITMAP_BIT_COUNT: u32 = 32;
const FIXTURE_BITMAP_BYTES: usize = FIXTURE_BITMAP_WIDTH as usize
    * FIXTURE_BITMAP_HEIGHT as usize
    * (FIXTURE_BITMAP_BIT_COUNT as usize / 8);
const FIXTURE_PALETTE_VERSION: u16 = 0x0300;
const BITMAPV5_RED_MASK: u32 = 0x00FF_0000;
const BITMAPV5_GREEN_MASK: u32 = 0x0000_FF00;
const BITMAPV5_BLUE_MASK: u32 = 0x0000_00FF;
const BITMAPV5_ALPHA_MASK: u32 = 0xFF00_0000;

const PNG_SIGNATURE: [u8; 8] = [0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A];
const PNG_IHDR_LENGTH: u32 = 13;
const PNG_BIT_DEPTH: u8 = 8;
const PNG_COLOR_TYPE_RGBA: u8 = 6;
const PNG_COMPRESSION: u8 = 0;
const PNG_FILTER: u8 = 0;
const PNG_INTERLACE: u8 = 0;

const HTML_START_FRAGMENT: &str = "<!--StartFragment-->";
const HTML_END_FRAGMENT: &str = "<!--EndFragment-->";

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

/// The registered name of the marker that excludes content from monitor
/// processing.
pub(super) const EXCLUDE_FROM_MONITORING_MARKER: &str =
    "ExcludeClipboardContentFromMonitorProcessing";
/// The registered name of the marker that asks clipboard viewers to ignore the
/// content.
pub(super) const CLIPBOARD_VIEWER_IGNORE_MARKER: &str = "Clipboard Viewer Ignore";
/// The registered name of the marker that controls clipboard history inclusion.
pub(super) const CAN_INCLUDE_IN_HISTORY_MARKER: &str = "CanIncludeInClipboardHistory";

/// The registered names of all three sensitivity markers.
pub(super) const MARKERS: [&str; 3] = [
    EXCLUDE_FROM_MONITORING_MARKER,
    CLIPBOARD_VIEWER_IGNORE_MARKER,
    CAN_INCLUDE_IN_HISTORY_MARKER,
];

const CAN_INCLUDE_DWORD_ZERO: [u8; 4] = 0u32.to_le_bytes();

const MARKER_BLOCKS: [(&str, &[u8]); 3] = [
    (
        EXCLUDE_FROM_MONITORING_MARKER,
        b"exclude clipboard monitor processing",
    ),
    (CLIPBOARD_VIEWER_IGNORE_MARKER, b"clipboard viewer ignore"),
    (CAN_INCLUDE_IN_HISTORY_MARKER, &CAN_INCLUDE_DWORD_ZERO),
];

const OPEN_ATTEMPTS: usize = 100;
const OPEN_BACKOFF: Duration = Duration::from_millis(10);
const SNAPSHOT_ATTEMPTS: usize = 3;
const SNAPSHOT_RETRY_BACKOFF: Duration = Duration::from_millis(10);
const FIXTURE_WINDOW_CLASS_PREFIX: &str = "RappelClipboardFixtureWindow";
const FIXTURE_WINDOW_THREAD_NAME: &str = "rappel-clipboard-fixture-window";
const CONTENTION_HOLDER_THREAD_NAME: &str = "rappel-clipboard-contention-holder";
const CONTENTION_DROP_JOIN_TIMEOUT: Duration = Duration::from_secs(2);

static NEXT_FORMAT_INDEX: AtomicU32 = AtomicU32::new(1);
static NEXT_WINDOW_CLASS_INDEX: AtomicU32 = AtomicU32::new(1);

/// A hidden message-only window whose handle owns the fixture's clipboard
/// sessions. The window lives on a dedicated thread that pumps messages so
/// synchronous clipboard notifications are handled without blocking restore.
struct FixtureWindow {
    hwnd: HWND,
    pump: Option<thread::JoinHandle<()>>,
}

impl FixtureWindow {
    fn create() -> Result<Self, String> {
        let index = NEXT_WINDOW_CLASS_INDEX.fetch_add(1, Ordering::Relaxed);
        let class_name_text = format!("{FIXTURE_WINDOW_CLASS_PREFIX}.{index}");
        let (ready_tx, ready_rx) = mpsc::channel();
        let pump = thread::Builder::new()
            .name(FIXTURE_WINDOW_THREAD_NAME.to_owned())
            .spawn(move || run_fixture_window_thread(&class_name_text, ready_tx))
            .map_err(|error| format!("could not spawn the fixture window pump thread: {error}"))?;
        match ready_rx.recv() {
            Ok(Ok(hwnd)) => Ok(Self {
                hwnd,
                pump: Some(pump),
            }),
            Ok(Err(error)) => {
                let _ = pump.join();
                Err(error)
            }
            Err(_) => {
                let _ = pump.join();
                Err("fixture window pump thread exited before reporting its window".to_owned())
            }
        }
    }
}

impl Drop for FixtureWindow {
    fn drop(&mut self) {
        let _ = unsafe { PostMessageW(self.hwnd, WM_CLOSE, 0, 0) };
        if let Some(pump) = self.pump.take() {
            let _ = pump.join();
        }
    }
}

fn run_fixture_window_thread(class_name_text: &str, ready: mpsc::Sender<Result<HWND, String>>) {
    let mut class_name: Vec<u16> = class_name_text.encode_utf16().collect();
    class_name.push(0);
    let module = unsafe { GetModuleHandleW(ptr::null()) };
    if module == 0 {
        let error = unsafe { GetLastError() };
        let _ = ready.send(Err(format!(
            "GetModuleHandleW failed for the fixture window (Win32 error {error})"
        )));
        return;
    }
    let window_class = WNDCLASSEXW {
        cbSize: u32::try_from(std::mem::size_of::<WNDCLASSEXW>())
            .expect("WNDCLASSEXW size fits in u32"),
        style: 0,
        lpfnWndProc: Some(fixture_window_proc),
        cbClsExtra: 0,
        cbWndExtra: 0,
        hInstance: module,
        hIcon: 0,
        hCursor: 0,
        hbrBackground: 0,
        lpszMenuName: ptr::null(),
        lpszClassName: class_name.as_ptr(),
        hIconSm: 0,
    };
    if unsafe { RegisterClassExW(&window_class) } == 0 {
        let error = unsafe { GetLastError() };
        let _ = ready.send(Err(format!(
            "RegisterClassExW failed for {class_name_text:?} (Win32 error {error})"
        )));
        return;
    }
    let window_name = [0u16];
    let hwnd = unsafe {
        CreateWindowExW(
            0,
            class_name.as_ptr(),
            window_name.as_ptr(),
            0,
            0,
            0,
            0,
            0,
            HWND_MESSAGE,
            0,
            module,
            ptr::null(),
        )
    };
    if hwnd == 0 {
        let error = unsafe { GetLastError() };
        let _ = unsafe { UnregisterClassW(class_name.as_ptr(), module) };
        let _ = ready.send(Err(format!(
            "CreateWindowExW failed for {class_name_text:?} (Win32 error {error})"
        )));
        return;
    }
    if ready.send(Ok(hwnd)).is_err() {
        unsafe {
            let _ = DestroyWindow(hwnd);
            let _ = UnregisterClassW(class_name.as_ptr(), module);
        }
        return;
    }
    let mut message: MSG = unsafe { std::mem::zeroed() };
    loop {
        let result = unsafe { GetMessageW(&mut message, 0, 0, 0) };
        if result <= 0 {
            break;
        }
        unsafe {
            TranslateMessage(&message);
            DispatchMessageW(&message);
        }
    }
    unsafe {
        let _ = DestroyWindow(hwnd);
        let _ = UnregisterClassW(class_name.as_ptr(), module);
    }
}

unsafe extern "system" fn fixture_window_proc(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match message {
        WM_CLOSE => {
            if unsafe { DestroyWindow(hwnd) } == 0 {
                unsafe { PostQuitMessage(0) };
            }
            0
        }
        WM_DESTROY => {
            unsafe { PostQuitMessage(0) };
            0
        }
        _ => unsafe { DefWindowProcW(hwnd, message, wparam, lparam) },
    }
}

/// A clipboard open that is always closed when the guard drops.
struct ClipboardGuard {
    _owner: HWND,
}

impl ClipboardGuard {
    fn open(owner: HWND) -> Result<Self, String> {
        for attempt in 0..OPEN_ATTEMPTS {
            if unsafe { OpenClipboard(owner) } != 0 {
                return Ok(Self { _owner: owner });
            }
            let error = unsafe { GetLastError() };
            if error != ERROR_ACCESS_DENIED {
                return Err(format!("OpenClipboard failed (Win32 error {error})"));
            }
            if attempt + 1 < OPEN_ATTEMPTS {
                thread::sleep(OPEN_BACKOFF);
            }
        }
        Err(format!(
            "OpenClipboard failed after {OPEN_ATTEMPTS} attempts (Win32 error {ERROR_ACCESS_DENIED})"
        ))
    }
}

impl Drop for ClipboardGuard {
    fn drop(&mut self) {
        let _ = unsafe { CloseClipboard() };
    }
}

/// Shared state between the contention holder thread and its handle.
#[derive(Default)]
struct ContentionState {
    holding: bool,
    released: bool,
    finished: bool,
    error: Option<String>,
}

type SharedContention = Arc<(Mutex<ContentionState>, Condvar)>;

fn lock_contention(shared: &SharedContention) -> MutexGuard<'_, ContentionState> {
    let (lock, _) = &**shared;
    lock.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn contention_summary(state: &ContentionState) -> String {
    format!(
        "holding={} released={} finished={} error={}",
        state.holding,
        state.released,
        state.finished,
        state.error.as_deref().unwrap_or("none")
    )
}

/// A helper thread that holds the clipboard open with its own message-only
/// owner window so tests can exercise read contention deterministically.
pub(super) struct ContentionHolder {
    shared: SharedContention,
    handle: Option<thread::JoinHandle<()>>,
}

impl ContentionHolder {
    /// Spawns the holder thread, which owns the clipboard for up to
    /// `hold_duration`.
    pub(super) fn start(hold_duration: Duration) -> Self {
        let shared: SharedContention =
            Arc::new((Mutex::new(ContentionState::default()), Condvar::new()));
        let thread_shared = Arc::clone(&shared);
        match thread::Builder::new()
            .name(CONTENTION_HOLDER_THREAD_NAME.to_owned())
            .spawn(move || run_contention_holder(&thread_shared, hold_duration))
        {
            Ok(handle) => Self {
                shared,
                handle: Some(handle),
            },
            Err(error) => {
                let (_, condvar) = &*shared;
                {
                    let mut state = lock_contention(&shared);
                    state.error = Some(format!(
                        "could not spawn the clipboard contention holder thread: {error}"
                    ));
                    state.finished = true;
                }
                condvar.notify_all();
                Self {
                    shared,
                    handle: None,
                }
            }
        }
    }

    /// Waits up to `timeout` for the holder to open and hold the clipboard.
    pub(super) fn wait_until_holding(&self, timeout: Duration) -> Result<(), String> {
        let (_, condvar) = &*self.shared;
        let deadline = Instant::now() + timeout;
        let state = wait_until(
            condvar,
            lock_contention(&self.shared),
            deadline,
            Instant::now,
            |state| state.holding || state.error.is_some() || state.finished,
        );
        if state.holding {
            return Ok(());
        }
        if let Some(error) = &state.error {
            return Err(format!(
                "clipboard contention holder failed: {error}; {}",
                contention_summary(&state)
            ));
        }
        if state.finished {
            return Err(format!(
                "clipboard contention holder finished before holding the clipboard; {}",
                contention_summary(&state)
            ));
        }
        Err(format!(
            "timed out after {:.3}s waiting for the clipboard contention holder; {}",
            timeout.as_secs_f64(),
            contention_summary(&state)
        ))
    }

    /// Tells the holder to close the clipboard and finish.
    pub(super) fn release(&self) {
        let (_, condvar) = &*self.shared;
        lock_contention(&self.shared).released = true;
        condvar.notify_all();
    }

    /// Formats the holder state for failure diagnostics.
    pub(super) fn summary(&self) -> String {
        let state = lock_contention(&self.shared);
        contention_summary(&state)
    }

    fn wait_for_finish(&self, timeout: Duration) -> bool {
        let (_, condvar) = &*self.shared;
        let deadline = Instant::now() + timeout;
        wait_until(
            condvar,
            lock_contention(&self.shared),
            deadline,
            Instant::now,
            |state| state.finished,
        )
        .finished
    }
}

impl Drop for ContentionHolder {
    fn drop(&mut self) {
        self.release();
        let finished = self.wait_for_finish(CONTENTION_DROP_JOIN_TIMEOUT);
        if finished {
            if let Some(handle) = self.handle.take() {
                let _ = handle.join();
            }
        } else {
            let _ = self.handle.take();
        }
    }
}

fn run_contention_holder(shared: &SharedContention, hold_duration: Duration) {
    let result = hold_clipboard(shared, hold_duration);
    let (_, condvar) = &**shared;
    {
        let mut state = lock_contention(shared);
        if let Err(error) = result {
            state.error = Some(error);
        }
        state.holding = false;
        state.finished = true;
    }
    condvar.notify_all();
}

fn hold_clipboard(shared: &SharedContention, hold_duration: Duration) -> Result<(), String> {
    let window = FixtureWindow::create().map_err(|error| {
        format!("clipboard contention holder could not create its owner window: {error}")
    })?;
    let guard = match ClipboardGuard::open(window.hwnd) {
        Ok(guard) => guard,
        Err(error) => {
            drop(window);
            return Err(format!(
                "clipboard contention holder could not open the clipboard with owner window: {error}"
            ));
        }
    };
    {
        let (_, condvar) = &**shared;
        let mut state = lock_contention(shared);
        state.holding = true;
        condvar.notify_all();
        let deadline = Instant::now() + hold_duration;
        drop(wait_until(
            condvar,
            state,
            deadline,
            Instant::now,
            |state| state.released,
        ));
    }
    drop(guard);
    drop(window);
    Ok(())
}

/// A global allocation that is freed unless ownership is transferred to the
/// clipboard.
struct ClipboardBlock(HGLOBAL);

impl ClipboardBlock {
    fn allocate(bytes: &[u8]) -> Result<Self, String> {
        Self::allocate_len(bytes.len())
    }

    fn allocate_len(length: usize) -> Result<Self, String> {
        let handle = unsafe { GlobalAlloc(GMEM_MOVEABLE, length) };
        if handle.is_null() {
            let error = unsafe { GetLastError() };
            return Err(format!(
                "GlobalAlloc failed for {length} bytes (Win32 error {error})"
            ));
        }
        Ok(Self(handle))
    }

    fn handle(&self) -> HGLOBAL {
        self.0
    }

    fn fill(&self, bytes: &[u8]) -> Result<(), String> {
        self.with_locked(bytes.len(), |pointer| {
            if !bytes.is_empty() {
                unsafe {
                    ptr::copy_nonoverlapping(bytes.as_ptr(), pointer, bytes.len());
                }
            }
        })
    }

    fn fill_pattern(&self, length: usize) -> Result<(), String> {
        self.with_locked(length, |pointer| write_pattern(pointer, length))
    }

    fn with_locked(&self, length: usize, fill: impl FnOnce(*mut u8)) -> Result<(), String> {
        let pointer = unsafe { GlobalLock(self.0) };
        if pointer.is_null() {
            if length == 0 {
                return Ok(());
            }
            let error = unsafe { GetLastError() };
            return Err(format!(
                "GlobalLock failed for {length} bytes (Win32 error {error})"
            ));
        }
        fill(pointer.cast::<u8>());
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

/// A GDI object that is deleted unless ownership is transferred to the
/// clipboard.
struct ClipboardGdiObject(HGDIOBJ);

impl ClipboardGdiObject {
    fn bitmap() -> Result<Self, String> {
        let bits = [0u8; FIXTURE_BITMAP_BYTES];
        let handle = unsafe {
            CreateBitmap(
                FIXTURE_BITMAP_WIDTH,
                FIXTURE_BITMAP_HEIGHT,
                FIXTURE_BITMAP_PLANES,
                FIXTURE_BITMAP_BIT_COUNT,
                bits.as_ptr().cast(),
            )
        };
        if handle == 0 {
            let error = unsafe { GetLastError() };
            return Err(format!("CreateBitmap failed (Win32 error {error})"));
        }
        Ok(Self(handle))
    }

    fn palette() -> Result<Self, String> {
        let palette = LOGPALETTE {
            palVersion: FIXTURE_PALETTE_VERSION,
            palNumEntries: 1,
            palPalEntry: [PALETTEENTRY {
                peRed: 0,
                peGreen: 0,
                peBlue: 0,
                peFlags: 0,
            }],
        };
        let handle = unsafe { CreatePalette(&palette) };
        if handle == 0 {
            let error = unsafe { GetLastError() };
            return Err(format!("CreatePalette failed (Win32 error {error})"));
        }
        Ok(Self(handle))
    }

    fn as_handle(&self) -> HANDLE {
        self.0 as HANDLE
    }
}

impl Drop for ClipboardGdiObject {
    fn drop(&mut self) {
        if self.0 != 0 {
            unsafe {
                DeleteObject(self.0);
            }
        }
    }
}

/// One clipboard item to place during a single clipboard session.
pub(super) enum FixtureItem {
    /// A raw global-memory block for `format_id`.
    Block { format_id: u32, bytes: Vec<u8> },
    /// A generated pattern block of `length` bytes for `format_id`, filled in
    /// place without materializing the bytes in a temporary buffer.
    Pattern { format_id: u32, length: usize },
    /// A real `HBITMAP` set as `CF_BITMAP`.
    Bitmap,
}

/// The result of attempting to place only a palette on the clipboard.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum PaletteAttempt {
    /// The palette was set on the clipboard.
    Set,
    /// The palette could not be constructed or set.
    Rejected(String),
}

/// Independent fixture that writes and observes the real Windows clipboard.
pub(super) struct Fixture {
    window: FixtureWindow,
}

impl Fixture {
    /// Clears the clipboard through the fixture. The caller must hold the suite
    /// lock.
    pub(super) fn new() -> Self {
        let window = FixtureWindow::create().unwrap_or_else(|error| {
            panic!("could not create the fixture clipboard owner window: {error}")
        });
        let fixture = Self { window };
        fixture.clear();
        fixture
    }

    fn owner(&self) -> HWND {
        self.window.hwnd
    }

    /// Opens the clipboard, empties it and closes it.
    pub(super) fn clear(&self) {
        if let Err(error) = self.try_clear() {
            panic!("could not clear clipboard: {error}");
        }
    }

    fn try_clear(&self) -> Result<(), String> {
        self.replace_clipboard(|| Ok(()))
    }

    /// Replaces the clipboard content with the given raw blocks.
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
        self.replace_clipboard(|| {
            for &(format_id, bytes) in blocks {
                set_clipboard_block(format_id, bytes)?;
            }
            Ok(())
        })
    }

    /// Replaces the clipboard content with the given items in one clipboard
    /// session.
    pub(super) fn try_set_items(&self, items: &[FixtureItem]) -> Result<(), String> {
        self.replace_clipboard(|| {
            for item in items {
                match item {
                    FixtureItem::Block { format_id, bytes } => {
                        set_clipboard_block(*format_id, bytes)?;
                    }
                    FixtureItem::Pattern { format_id, length } => {
                        set_clipboard_pattern_block(*format_id, *length)?;
                    }
                    FixtureItem::Bitmap => {
                        set_clipboard_handle(CF_BITMAP, ClipboardGdiObject::bitmap()?)?;
                    }
                }
            }
            Ok(())
        })
    }

    /// Replaces the clipboard content with only a real `HPALETTE` on
    /// `CF_PALETTE`.
    pub(super) fn try_set_palette_only(&self) -> Result<PaletteAttempt, String> {
        self.replace_clipboard(|| {
            let palette = match ClipboardGdiObject::palette() {
                Ok(palette) => palette,
                Err(error) => return Ok(PaletteAttempt::Rejected(error)),
            };
            match set_clipboard_handle(CF_PALETTE, palette) {
                Ok(()) => Ok(PaletteAttempt::Set),
                Err(error) => Ok(PaletteAttempt::Rejected(error)),
            }
        })
    }

    /// Opens and closes the clipboard once through the fixture.
    pub(super) fn try_open(&self) -> Result<(), String> {
        let _guard = ClipboardGuard::open(self.owner())?;
        Ok(())
    }

    fn replace_clipboard<T>(&self, fill: impl FnOnce() -> Result<T, String>) -> Result<T, String> {
        let guard = ClipboardGuard::open(self.owner())?;
        let cleared = unsafe { EmptyClipboard() };
        if cleared == 0 {
            let error = unsafe { GetLastError() };
            return Err(format!("EmptyClipboard failed (Win32 error {error})"));
        }
        let result = fill()?;
        drop(guard);
        Ok(result)
    }

    /// Reads one non-denied clipboard block's raw bytes.
    pub(super) fn read_block(&self, format_id: u32) -> Result<Option<Vec<u8>>, String> {
        if is_denied_handle(format_id) {
            return Ok(None);
        }
        let _guard = ClipboardGuard::open(self.owner())?;
        let Some((global, _)) = clipboard_global(format_id)? else {
            return Ok(None);
        };
        let size = clipboard_block_size(format_id, global)?;
        if size == 0 || size > READ_CEILING {
            return Ok(None);
        }
        read_locked(format_id, global, size).map(Some)
    }

    /// Reads the current clipboard sequence number.
    pub(super) fn sequence(&self) -> Option<u32> {
        current_sequence()
    }

    /// Opens the clipboard and records every enumerated format in order.
    pub(super) fn snapshot(&self, context: &str) -> Snapshot {
        let mut last_error = String::new();
        for attempt in 0..SNAPSHOT_ATTEMPTS {
            match self.try_snapshot() {
                Ok(snapshot) => return snapshot,
                Err(error) => {
                    last_error = error;
                    if attempt + 1 < SNAPSHOT_ATTEMPTS {
                        thread::sleep(SNAPSHOT_RETRY_BACKOFF);
                    }
                }
            }
        }
        panic!(
            "{context}: could not snapshot clipboard after {SNAPSHOT_ATTEMPTS} attempts: {last_error}"
        );
    }

    fn try_snapshot(&self) -> Result<Snapshot, String> {
        let _guard = ClipboardGuard::open(self.owner())?;
        let sequence = self.sequence();
        let mut formats = Vec::new();
        let mut current = 0;
        loop {
            unsafe { SetLastError(NO_ERROR) };
            let format_id = unsafe { EnumClipboardFormats(current) };
            if format_id == 0 {
                let error = unsafe { GetLastError() };
                if error != NO_ERROR {
                    return Err(format!(
                        "EnumClipboardFormats failed after {} format(s) (Win32 error {error})",
                        formats.len()
                    ));
                }
                break;
            }
            formats.push(snapshot_format(format_id));
            current = format_id;
        }
        Ok(Snapshot { sequence, formats })
    }

    /// Registers a unique test format name and returns its id and exact name.
    pub(super) fn register_format(&self, slug: &str) -> RegisteredFormat {
        register_format(slug)
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = self.try_clear();
    }
}

/// A registered clipboard format's id and exact registered name.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct RegisteredFormat {
    pub(super) id: u32,
    pub(super) name: String,
}

/// Registers a unique test format name and returns its id and exact name.
pub(super) fn register_format(slug: &str) -> RegisteredFormat {
    let index = NEXT_FORMAT_INDEX.fetch_add(1, Ordering::Relaxed);
    let name = format!("rappel.test.{slug}.{index}");
    let id = register_named_format(&name);
    RegisteredFormat { id, name }
}

/// A registered format with a distinct payload ready for placement.
pub(super) struct RegisteredBlock {
    pub(super) format: RegisteredFormat,
    pub(super) bytes: Vec<u8>,
}

/// Registers `count` distinct formats with distinct non-empty payloads in
/// placement order.
pub(super) fn distinct_registered_blocks(
    fixture: &Fixture,
    slug: &str,
    count: usize,
) -> Vec<RegisteredBlock> {
    (0..count)
        .map(|index| {
            let format = fixture.register_format(slug);
            let bytes = format!("{slug}-payload-{index:03}").into_bytes();
            RegisteredBlock { format, bytes }
        })
        .collect()
}

/// Registers an exact clipboard format name and returns its format id.
pub(super) fn register_named_format(name: &str) -> u32 {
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
    pub(super) read_error: Option<String>,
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
            .field("read_error", &self.read_error)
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
        push_formats(&mut summary, &self.formats);
        summary.push(']');
        summary
    }

    /// Formats the sequence, format count and edge formats without listing
    /// every format of a large snapshot.
    pub(super) fn brief_summary(&self) -> String {
        let total = self.formats.len();
        let mut summary = format!(
            "sequence={:?} format_count={total} formats=[",
            self.sequence
        );
        if total <= BRIEF_SUMMARY_EDGE_FORMATS * 2 {
            push_formats(&mut summary, &self.formats);
        } else {
            push_formats(&mut summary, &self.formats[..BRIEF_SUMMARY_EDGE_FORMATS]);
            let omitted = total - BRIEF_SUMMARY_EDGE_FORMATS * 2;
            let _ = write!(summary, ", ... {omitted} formats omitted ... , ");
            push_formats(
                &mut summary,
                &self.formats[total - BRIEF_SUMMARY_EDGE_FORMATS..],
            );
        }
        summary.push(']');
        summary
    }
}

/// Appends formats' metadata separated by commas.
fn push_formats(summary: &mut String, formats: &[FormatSnapshot]) {
    for (index, format) in formats.iter().enumerate() {
        if index > 0 {
            summary.push_str(", ");
        }
        let bytes_len = format.bytes.as_ref().map(Vec::len);
        let _ = write!(
            summary,
            "{{id=0x{:04X} name={:?} size={:?} lock_count={:?} bytes_len={:?} denied={}",
            format.id, format.name, format.size, format.lock_count, bytes_len, format.denied
        );
        if let Some(error) = &format.read_error {
            let _ = write!(summary, " read_error={error:?}");
        }
        summary.push('}');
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
    store_clipboard_block(format_id, block)
}

fn set_clipboard_pattern_block(format_id: u32, length: usize) -> Result<(), String> {
    if length == 0 {
        return Err(format!(
            "pattern block for format {format_id} must be non-empty"
        ));
    }
    let block = ClipboardBlock::allocate_len(length)?;
    block.fill_pattern(length)?;
    store_clipboard_block(format_id, block)
}

fn store_clipboard_block(format_id: u32, block: ClipboardBlock) -> Result<(), String> {
    store_clipboard_data(format_id, block.handle() as HANDLE)?;
    std::mem::forget(block);
    Ok(())
}

/// Writes the repeating fixture pattern into a global block in chunks.
fn write_pattern(pointer: *mut u8, length: usize) {
    let mut chunk = [0u8; BLOCK_PATTERN_CHUNK];
    for (index, byte) in chunk.iter_mut().enumerate() {
        *byte = pattern_byte(index);
    }
    let mut offset = 0;
    let mut remaining = length;
    while remaining > 0 {
        let count = remaining.min(chunk.len());
        unsafe {
            ptr::copy_nonoverlapping(chunk.as_ptr(), pointer.add(offset), count);
        }
        offset += count;
        remaining -= count;
    }
}

fn pattern_byte(index: usize) -> u8 {
    ((index % BLOCK_PATTERN_PERIOD) as u8)
        .wrapping_mul(13)
        .wrapping_add(7)
}

/// Whether `bytes` carry the repeating fixture pattern from offset zero.
pub(super) fn is_pattern_block(bytes: &[u8]) -> bool {
    bytes
        .iter()
        .enumerate()
        .all(|(index, &byte)| byte == pattern_byte(index))
}

fn set_clipboard_handle(format_id: u32, object: ClipboardGdiObject) -> Result<(), String> {
    store_clipboard_data(format_id, object.as_handle())?;
    std::mem::forget(object);
    Ok(())
}

fn store_clipboard_data(format_id: u32, handle: HANDLE) -> Result<(), String> {
    let stored = unsafe { SetClipboardData(format_id, handle) };
    if stored == 0 {
        let error = unsafe { GetLastError() };
        return Err(format!(
            "SetClipboardData failed for format {format_id} (Win32 error {error})"
        ));
    }
    Ok(())
}

fn snapshot_format(format_id: u32) -> FormatSnapshot {
    // Denied handle formats are recorded by identity only; their handles are
    // never read, sized, locked or freed.
    if is_denied_handle(format_id) {
        return FormatSnapshot {
            id: format_id,
            name: None,
            size: None,
            lock_count: None,
            bytes: None,
            denied: true,
            read_error: None,
        };
    }
    let name = format_name(format_id);
    let (global, flags) = match clipboard_global(format_id) {
        Ok(Some(pair)) => pair,
        Ok(None) => {
            return FormatSnapshot {
                id: format_id,
                name,
                size: None,
                lock_count: None,
                bytes: None,
                denied: false,
                read_error: None,
            };
        }
        Err(error) => {
            return FormatSnapshot {
                id: format_id,
                name,
                size: None,
                lock_count: None,
                bytes: None,
                denied: false,
                read_error: Some(error),
            };
        }
    };
    let lock_count = Some(flags & GMEM_LOCKCOUNT);
    let size = match clipboard_block_size(format_id, global) {
        Ok(size) => size,
        Err(error) => {
            return FormatSnapshot {
                id: format_id,
                name,
                size: None,
                lock_count,
                bytes: None,
                denied: false,
                read_error: Some(error),
            };
        }
    };
    let (bytes, read_error) = if size == 0 || size > READ_CEILING {
        (None, None)
    } else {
        match read_locked(format_id, global, size) {
            Ok(bytes) => (Some(bytes), None),
            Err(error) => (None, Some(error)),
        }
    };
    FormatSnapshot {
        id: format_id,
        name,
        size: Some(size),
        lock_count,
        bytes,
        denied: false,
        read_error,
    }
}

fn clipboard_block_size(format_id: u32, global: HGLOBAL) -> Result<u64, String> {
    unsafe { SetLastError(NO_ERROR) };
    let size = unsafe { GlobalSize(global) } as u64;
    if size == 0 {
        let error = unsafe { GetLastError() };
        if error != NO_ERROR {
            return Err(format!(
                "GlobalSize failed for format {format_id} (Win32 error {error})"
            ));
        }
    }
    Ok(size)
}

fn read_locked(format_id: u32, global: HGLOBAL, size: u64) -> Result<Vec<u8>, String> {
    let length = usize::try_from(size)
        .map_err(|_| format!("block size {size} for format {format_id} does not fit in usize"))?;
    let mut buffer = vec![0u8; length];
    let pointer = unsafe { GlobalLock(global) };
    if pointer.is_null() {
        let error = unsafe { GetLastError() };
        return Err(format!(
            "GlobalLock failed for format {format_id} ({length} bytes, Win32 error {error})"
        ));
    }
    unsafe {
        ptr::copy_nonoverlapping(pointer.cast::<u8>(), buffer.as_mut_ptr(), length);
    }
    unlock_global(global).map_err(|error| {
        format!("GlobalUnlock failed for format {format_id} (Win32 error {error})")
    })?;
    Ok(buffer)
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

fn clipboard_global(format_id: u32) -> Result<Option<(HGLOBAL, u32)>, String> {
    if is_denied_handle(format_id) {
        return Ok(None);
    }
    unsafe { SetLastError(NO_ERROR) };
    let handle: HANDLE = unsafe { GetClipboardData(format_id) };
    if handle == 0 {
        let error = unsafe { GetLastError() };
        if error == NO_ERROR {
            return Ok(None);
        }
        return Err(format!(
            "GetClipboardData failed for format {format_id} (Win32 error {error})"
        ));
    }
    let global = handle as HGLOBAL;
    unsafe { SetLastError(NO_ERROR) };
    let flags = unsafe { GlobalFlags(global) };
    if flags == GMEM_INVALID_HANDLE {
        let error = unsafe { GetLastError() };
        if error == NO_ERROR {
            return Err(format!(
                "GlobalFlags reported an invalid global handle for format {format_id}"
            ));
        }
        return Err(format!(
            "GlobalFlags failed for format {format_id} (Win32 error {error})"
        ));
    }
    Ok(Some((global, flags)))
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

/// Selects which system code page encodes legacy text.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum LegacyCodePage {
    Ansi,
    Oem,
}

/// A non-ASCII text sample encoded under both system code pages.
pub(super) struct LegacyText {
    pub(super) text: String,
    pub(super) ansi: Vec<u8>,
    pub(super) oem: Vec<u8>,
}

/// Finds a non-ASCII text that encodes losslessly under both the system ANSI
/// and the system OEM code page, along with both of its encodings.
pub(super) fn legacy_text() -> LegacyText {
    const CANDIDATES: [&str; 5] = ["café", "naïve", "über", "ñ", "ç"];
    let mut failures = Vec::new();
    for &candidate in &CANDIDATES {
        let ansi = try_encode_legacy(candidate, LegacyCodePage::Ansi);
        let oem = try_encode_legacy(candidate, LegacyCodePage::Oem);
        match (ansi, oem) {
            (Ok(ansi), Ok(oem)) => {
                return LegacyText {
                    text: candidate.to_owned(),
                    ansi,
                    oem,
                };
            }
            (ansi, oem) => {
                let describe = |result: &Result<Vec<u8>, String>| match result {
                    Ok(_) => String::from("ok"),
                    Err(error) => error.clone(),
                };
                failures.push(format!(
                    "{candidate:?} (ANSI: {}; OEM: {})",
                    describe(&ansi),
                    describe(&oem)
                ));
            }
        }
    }
    let ansi_code_page = unsafe { GetACP() };
    let oem_code_page = unsafe { GetOEMCP() };
    panic!(
        "no candidate text encodes losslessly under both system code pages \
         (GetACP()={ansi_code_page}, GetOEMCP()={oem_code_page}): {}",
        failures.join(", ")
    );
}

/// Encodes `text` with the actual system code page and asserts that the
/// encoding is lossless.
pub(super) fn encode_legacy(text: &str, code_page: LegacyCodePage) -> Vec<u8> {
    match try_encode_legacy(text, code_page) {
        Ok(bytes) => bytes,
        Err(error) => panic!("could not encode legacy text: {error}"),
    }
}

#[derive(Clone, Copy)]
struct SystemCodePage {
    legacy: LegacyCodePage,
    id: u32,
    number: u32,
}

impl LegacyCodePage {
    fn system(self) -> SystemCodePage {
        match self {
            Self::Ansi => SystemCodePage {
                legacy: self,
                id: CP_ACP,
                number: unsafe { GetACP() },
            },
            Self::Oem => SystemCodePage {
                legacy: self,
                id: CP_OEMCP,
                number: unsafe { GetOEMCP() },
            },
        }
    }
}

fn try_encode_legacy(text: &str, legacy: LegacyCodePage) -> Result<Vec<u8>, String> {
    if text.is_empty() {
        return Ok(Vec::new());
    }
    let code_page = legacy.system();
    let wide: Vec<u16> = text.encode_utf16().collect();
    let encoded = encode_wide(&wide, code_page, text)?;
    let units = decode_multi_byte(&encoded, code_page, text)?;
    let round_trip = String::from_utf16(&units).map_err(|_| {
        format!(
            "decoded bytes for {text:?} are not valid UTF-16 on code page {} ({:?})",
            code_page.number, code_page.legacy
        )
    })?;
    if round_trip != text {
        return Err(format!(
            "text {text:?} does not round-trip through code page {} ({:?}): decoded as {round_trip:?}",
            code_page.number, code_page.legacy
        ));
    }
    Ok(encoded)
}

fn encode_wide(wide: &[u16], code_page: SystemCodePage, text: &str) -> Result<Vec<u8>, String> {
    let wide_len = i32::try_from(wide.len()).map_err(|_| {
        format!(
            "text {text:?} has {} UTF-16 units, too many to encode on code page {} ({:?})",
            wide.len(),
            code_page.number,
            code_page.legacy
        )
    })?;
    let needed = unsafe {
        WideCharToMultiByte(
            code_page.id,
            0,
            wide.as_ptr(),
            wide_len,
            ptr::null_mut(),
            0,
            ptr::null(),
            ptr::null_mut(),
        )
    };
    if needed <= 0 {
        let error = unsafe { GetLastError() };
        return Err(format!(
            "WideCharToMultiByte size query failed for {text:?} on code page {} ({:?}, Win32 error {error})",
            code_page.number, code_page.legacy
        ));
    }
    let capacity = usize::try_from(needed).map_err(|_| {
        format!(
            "encoded length {needed} is invalid for {text:?} on code page {} ({:?})",
            code_page.number, code_page.legacy
        )
    })?;
    let mut encoded = vec![0u8; capacity];
    let mut used_default: BOOL = 0;
    let written = unsafe {
        WideCharToMultiByte(
            code_page.id,
            0,
            wide.as_ptr(),
            wide_len,
            encoded.as_mut_ptr(),
            needed,
            ptr::null(),
            &mut used_default,
        )
    };
    if written <= 0 {
        let error = unsafe { GetLastError() };
        return Err(format!(
            "WideCharToMultiByte conversion failed for {text:?} on code page {} ({:?}, Win32 error {error})",
            code_page.number, code_page.legacy
        ));
    }
    if written != needed {
        return Err(format!(
            "WideCharToMultiByte wrote {written} bytes instead of {needed} for {text:?} \
             on code page {} ({:?})",
            code_page.number, code_page.legacy
        ));
    }
    if used_default != 0 {
        return Err(format!(
            "text {text:?} is not lossless on code page {} ({:?}): \
             a default character was substituted",
            code_page.number, code_page.legacy
        ));
    }
    Ok(encoded)
}

fn decode_multi_byte(
    encoded: &[u8],
    code_page: SystemCodePage,
    text: &str,
) -> Result<Vec<u16>, String> {
    let input_len = i32::try_from(encoded.len()).map_err(|_| {
        format!(
            "encoded text for {text:?} has {} bytes, too many to decode on code page {} ({:?})",
            encoded.len(),
            code_page.number,
            code_page.legacy
        )
    })?;
    let decoded_units = unsafe {
        MultiByteToWideChar(
            code_page.id,
            0,
            encoded.as_ptr(),
            input_len,
            ptr::null_mut(),
            0,
        )
    };
    if decoded_units <= 0 {
        let error = unsafe { GetLastError() };
        return Err(format!(
            "MultiByteToWideChar size query failed for {text:?} on code page {} ({:?}, Win32 error {error})",
            code_page.number, code_page.legacy
        ));
    }
    let capacity = usize::try_from(decoded_units).map_err(|_| {
        format!(
            "decoded length {decoded_units} is invalid for {text:?} on code page {} ({:?})",
            code_page.number, code_page.legacy
        )
    })?;
    let mut units = vec![0u16; capacity];
    let decoded = unsafe {
        MultiByteToWideChar(
            code_page.id,
            0,
            encoded.as_ptr(),
            input_len,
            units.as_mut_ptr(),
            decoded_units,
        )
    };
    if decoded <= 0 {
        let error = unsafe { GetLastError() };
        return Err(format!(
            "MultiByteToWideChar conversion failed for {text:?} on code page {} ({:?}, Win32 error {error})",
            code_page.number, code_page.legacy
        ));
    }
    if decoded != decoded_units {
        return Err(format!(
            "MultiByteToWideChar wrote {decoded} units instead of {decoded_units} for \
             {text:?} on code page {} ({:?})",
            code_page.number, code_page.legacy
        ));
    }
    Ok(units)
}

#[derive(Clone, Copy)]
enum DropFilesEncoding {
    Ansi,
    Wide,
}

impl DropFilesEncoding {
    fn f_wide(self) -> u32 {
        match self {
            Self::Ansi => 0,
            Self::Wide => 1,
        }
    }
}

/// Builds a wide `DROPFILES` block listing `paths` as NUL-terminated UTF-16LE
/// strings followed by a final extra NUL terminator.
pub(super) fn dropfiles_wide(paths: &[&str]) -> Vec<u8> {
    let mut block = dropfiles_header(DropFilesEncoding::Wide);
    for &path in paths {
        for unit in path.encode_utf16() {
            block.extend_from_slice(&unit.to_le_bytes());
        }
        block.extend_from_slice(&0u16.to_le_bytes());
    }
    block.extend_from_slice(&0u16.to_le_bytes());
    block
}

/// Builds an ANSI `DROPFILES` block encoding `paths` under `code_page` as
/// NUL-terminated bytes followed by a final extra NUL terminator.
pub(super) fn dropfiles_ansi(paths: &[&str], code_page: LegacyCodePage) -> Vec<u8> {
    let mut block = dropfiles_header(DropFilesEncoding::Ansi);
    for &path in paths {
        block.extend_from_slice(&encode_legacy(path, code_page));
        block.push(0);
    }
    block.push(0);
    block
}

/// Builds a wide `DROPFILES` block whose single path is cut off without a
/// terminating NUL unit.
pub(super) fn truncated_wide_dropfiles(path: &str) -> Vec<u8> {
    let mut block = dropfiles_header(DropFilesEncoding::Wide);
    for unit in path.encode_utf16() {
        block.extend_from_slice(&unit.to_le_bytes());
    }
    block
}

fn dropfiles_header(encoding: DropFilesEncoding) -> Vec<u8> {
    let mut header = vec![0u8; DROPFILES_HEADER_LEN];
    let files_offset = DROPFILES_HEADER_LEN as u32;
    header[DROPFILES_PFILES_OFFSET..DROPFILES_PFILES_OFFSET + 4]
        .copy_from_slice(&files_offset.to_le_bytes());
    header[DROPFILES_FWIDE_OFFSET..DROPFILES_FWIDE_OFFSET + 4]
        .copy_from_slice(&encoding.f_wide().to_le_bytes());
    header
}

/// Builds a bottom-up 24-bit `CF_DIB` block with a 40-byte `BITMAPINFOHEADER`.
pub(super) fn dib_bottom_up(width: u32, height: u32) -> Vec<u8> {
    let height = i32::try_from(height).expect("DIB height must fit in i32");
    dib_24bpp(width, height)
}

/// Builds a top-down 24-bit `CF_DIB` block with a negative height.
pub(super) fn dib_top_down(width: u32, height: u32) -> Vec<u8> {
    let height = i32::try_from(height).expect("DIB height must fit in i32");
    dib_24bpp(width, -height)
}

fn dib_24bpp(width: u32, signed_height: i32) -> Vec<u8> {
    let width_i32 = i32::try_from(width).expect("DIB width must fit in i32");
    let row_length = (usize::try_from(width).expect("DIB width must fit in usize") * 3)
        .checked_add(3)
        .expect("DIB row length overflow")
        & !3;
    let height = usize::try_from(signed_height.unsigned_abs()).expect("DIB height fits");
    let pixel_length = row_length
        .checked_mul(height)
        .expect("DIB pixel length overflow");
    let size_image = u32::try_from(pixel_length).expect("DIB pixel data must fit in u32");

    let mut block = Vec::with_capacity(BITMAPINFOHEADER_SIZE as usize + pixel_length);
    block.extend_from_slice(&BITMAPINFOHEADER_SIZE.to_le_bytes());
    block.extend_from_slice(&width_i32.to_le_bytes());
    block.extend_from_slice(&signed_height.to_le_bytes());
    block.extend_from_slice(&DIB_PLANES.to_le_bytes());
    block.extend_from_slice(&DIB_24BPP.to_le_bytes());
    block.extend_from_slice(&BI_RGB.to_le_bytes());
    block.extend_from_slice(&size_image.to_le_bytes());
    block.extend_from_slice(&DIB_PIXELS_PER_METER.to_le_bytes());
    block.extend_from_slice(&DIB_PIXELS_PER_METER.to_le_bytes());
    block.extend_from_slice(&0u32.to_le_bytes());
    block.extend_from_slice(&0u32.to_le_bytes());
    block.extend(pixel_pattern(pixel_length));
    block
}

/// Builds a bottom-up 32-bit `CF_DIBV5` block with a 124-byte `BITMAPV5HEADER`,
/// `BI_BITFIELDS` standard BGRA masks and an sRGB color space.
pub(super) fn dibv5(width: u32, height: u32) -> Vec<u8> {
    let width_i32 = i32::try_from(width).expect("DIB width must fit in i32");
    let height_i32 = i32::try_from(height).expect("DIB height must fit in i32");
    let pixel_length = usize::try_from(width)
        .expect("DIB width must fit in usize")
        .checked_mul(usize::try_from(height).expect("DIB height must fit in usize"))
        .and_then(|pixels| pixels.checked_mul(4))
        .expect("DIBV5 pixel length overflow");
    let size_image = u32::try_from(pixel_length).expect("DIBV5 pixel data must fit in u32");

    let mut block = Vec::with_capacity(BITMAPV5HEADER_SIZE as usize + pixel_length);
    block.extend_from_slice(&BITMAPV5HEADER_SIZE.to_le_bytes());
    block.extend_from_slice(&width_i32.to_le_bytes());
    block.extend_from_slice(&height_i32.to_le_bytes());
    block.extend_from_slice(&DIB_PLANES.to_le_bytes());
    block.extend_from_slice(&DIB_32BPP.to_le_bytes());
    block.extend_from_slice(&BI_BITFIELDS.to_le_bytes());
    block.extend_from_slice(&size_image.to_le_bytes());
    block.extend_from_slice(&DIB_PIXELS_PER_METER.to_le_bytes());
    block.extend_from_slice(&DIB_PIXELS_PER_METER.to_le_bytes());
    block.extend_from_slice(&0u32.to_le_bytes());
    block.extend_from_slice(&0u32.to_le_bytes());
    block.extend_from_slice(&BITMAPV5_RED_MASK.to_le_bytes());
    block.extend_from_slice(&BITMAPV5_GREEN_MASK.to_le_bytes());
    block.extend_from_slice(&BITMAPV5_BLUE_MASK.to_le_bytes());
    block.extend_from_slice(&BITMAPV5_ALPHA_MASK.to_le_bytes());
    block.extend_from_slice(&LCS_SRGB.to_le_bytes());
    block.extend_from_slice(&[0u8; 36]);
    block.extend_from_slice(&0u32.to_le_bytes());
    block.extend_from_slice(&0u32.to_le_bytes());
    block.extend_from_slice(&0u32.to_le_bytes());
    block.extend_from_slice(&LCS_GM_IMAGES.to_le_bytes());
    block.extend_from_slice(&0u32.to_le_bytes());
    block.extend_from_slice(&0u32.to_le_bytes());
    block.extend_from_slice(&0u32.to_le_bytes());
    debug_assert_eq!(block.len(), BITMAPV5HEADER_SIZE as usize);
    block.extend(pixel_pattern(pixel_length));
    block
}

fn pixel_pattern(length: usize) -> Vec<u8> {
    (0..length)
        .map(|index| (index as u8).wrapping_mul(13).wrapping_add(7))
        .collect()
}

/// Builds a PNG signature followed by a valid `IHDR` chunk for `width` by
/// `height`.
pub(super) fn png_block(width: u32, height: u32) -> Vec<u8> {
    let mut ihdr = Vec::with_capacity(13);
    ihdr.extend_from_slice(&width.to_be_bytes());
    ihdr.extend_from_slice(&height.to_be_bytes());
    ihdr.extend_from_slice(&[
        PNG_BIT_DEPTH,
        PNG_COLOR_TYPE_RGBA,
        PNG_COMPRESSION,
        PNG_FILTER,
        PNG_INTERLACE,
    ]);
    let mut chunk = Vec::with_capacity(4 + ihdr.len());
    chunk.extend_from_slice(b"IHDR");
    chunk.extend_from_slice(&ihdr);

    let mut block = Vec::with_capacity(PNG_SIGNATURE.len() + 8 + chunk.len() + 4);
    block.extend_from_slice(&PNG_SIGNATURE);
    block.extend_from_slice(&PNG_IHDR_LENGTH.to_be_bytes());
    block.extend_from_slice(&chunk);
    block.extend_from_slice(&png_crc32(&chunk).to_be_bytes());
    block
}

fn png_crc32(bytes: &[u8]) -> u32 {
    let mut crc = 0xFFFF_FFFFu32;
    for &byte in bytes {
        crc ^= u32::from(byte);
        for _ in 0..8 {
            let mask = 0u32.wrapping_sub(crc & 1);
            crc = (crc >> 1) ^ (0xEDB8_8320 & mask);
        }
    }
    !crc
}

/// Builds a NUL-terminated UTF-16LE clipboard text block.
pub(super) fn utf16_text_block(text: &str) -> Vec<u8> {
    let mut block = Vec::with_capacity(text.len() * 2 + 2);
    for unit in text.encode_utf16() {
        block.extend_from_slice(&unit.to_le_bytes());
    }
    block.extend_from_slice(&0u16.to_le_bytes());
    block
}

/// Builds an `HTML Format` block with a computed ASCII header and fragment.
pub(super) fn html_format_block(fragment: &str) -> Vec<u8> {
    let html =
        format!("<html><body>{HTML_START_FRAGMENT}{fragment}{HTML_END_FRAGMENT}</body></html>");
    let fragment_start = html
        .find(HTML_START_FRAGMENT)
        .map(|offset| offset + HTML_START_FRAGMENT.len())
        .expect("generated HTML contains the fragment start");
    let fragment_end = html
        .find(HTML_END_FRAGMENT)
        .expect("generated HTML contains the fragment end");
    let header_length = format!(
        "Version:0.9\r\nStartHTML:{:010}\r\nEndHTML:{:010}\r\nStartFragment:{:010}\r\nEndFragment:{:010}\r\n",
        0, 0, 0, 0
    )
    .len();
    let start_html = header_length;
    let end_html = header_length + html.len();
    let start_fragment = header_length + fragment_start;
    let end_fragment = header_length + fragment_end;
    let header = format!(
        "Version:0.9\r\nStartHTML:{start_html:010}\r\nEndHTML:{end_html:010}\r\nStartFragment:{start_fragment:010}\r\nEndFragment:{end_fragment:010}\r\n"
    );
    debug_assert_eq!(header.len(), header_length);

    let mut block = Vec::with_capacity(header.len() + html.len());
    block.extend_from_slice(header.as_bytes());
    block.extend_from_slice(html.as_bytes());
    block
}

/// Builds a minimal balanced RTF block carrying an ASCII text body.
pub(super) fn rtf_block(text: &str) -> Vec<u8> {
    let mut block = String::from(r"{\rtf1\ansi\deff0{\fonttbl{\f0 Arial;}}\fs24 ");
    for character in text.chars() {
        match character {
            '\\' | '{' | '}' => {
                block.push('\\');
                block.push(character);
            }
            _ => block.push(character),
        }
    }
    block.push_str(r"\par}");
    block.into_bytes()
}

/// Builds a four-byte little-endian DWORD block.
pub(super) fn dword_block(value: u32) -> Vec<u8> {
    value.to_le_bytes().to_vec()
}

/// Builds a four-byte little-endian LCID block for `CF_LOCALE`.
pub(super) fn cf_locale_block(lcid: u32) -> Vec<u8> {
    dword_block(lcid)
}

/// Builds the full text bundle with its locale context block; closing this mix
/// does not advance the clipboard sequence.
pub(super) fn sequence_stable_text_blocks(text: &str) -> Vec<(u32, Vec<u8>)> {
    let mut legacy = text.as_bytes().to_vec();
    legacy.push(0);
    vec![
        (CF_UNICODETEXT, utf16_text_block(text)),
        (CF_TEXT, legacy.clone()),
        (CF_OEMTEXT, legacy),
        (CF_LOCALE, cf_locale_block(0x0409)),
    ]
}

/// Builds a non-empty payload for a sensitivity marker's registered name.
pub(super) fn marker_block(name: &str) -> Vec<u8> {
    MARKER_BLOCKS
        .iter()
        .find_map(|(marker, block)| marker.eq_ignore_ascii_case(name).then(|| block.to_vec()))
        .unwrap_or_else(|| panic!("unknown sensitivity marker format {name:?}"))
}
