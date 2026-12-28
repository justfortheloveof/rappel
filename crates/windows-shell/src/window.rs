//! Top-level window composition and focus, and the fatal error message box.

use std::mem::size_of;

use windows_sys::Win32::Foundation::{E_FAIL, E_OUTOFMEMORY};
use windows_sys::Win32::Graphics::Dwm::{
    DWM_BB_BLURREGION, DWM_BB_ENABLE, DWM_BLURBEHIND, DWMWA_CLOAK, DWMWA_TRANSITIONS_FORCEDISABLED,
    DwmEnableBlurBehindWindow, DwmSetWindowAttribute,
};
use windows_sys::Win32::Graphics::Gdi::{CreateRectRgn, DeleteObject};
use windows_sys::Win32::System::Threading::{AttachThreadInput, GetCurrentThreadId};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::SetFocus;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    BringWindowToTop, GetForegroundWindow, GetWindowThreadProcessId, MB_ICONERROR, MB_OK,
    MB_SETFOREGROUND, MessageBoxW, SetForegroundWindow,
};
use windows_sys::w;

/// Opts a top-level window into DWM per-pixel alpha composition.
///
/// The windowing layer makes its own opt-in while the window is still hidden
/// and never repeats it after the window is shown, so the root re-applies the
/// empty blur-behind region once it exists. A failing call returns its
/// HRESULT.
pub fn enable_transparent_background(hwnd: isize) -> Result<(), i32> {
    // SAFETY: an inverted rectangle creates the empty region used to request
    // alpha composition without blur. The caller owns the handle and it is
    // deleted before returning.
    let region = unsafe { CreateRectRgn(0, 0, -1, -1) };
    if region == 0 {
        return Err(E_OUTOFMEMORY);
    }
    let blur_behind = DWM_BLURBEHIND {
        dwFlags: DWM_BB_ENABLE | DWM_BB_BLURREGION,
        fEnable: true.into(),
        hRgnBlur: region,
        fTransitionOnMaximized: false.into(),
    };
    // SAFETY: `hwnd` is a live top-level window and `blur_behind` is a valid
    // descriptor for the empty region until the call returns.
    let result = unsafe { DwmEnableBlurBehindWindow(hwnd, &blur_behind) };
    // SAFETY: `region` is the GDI region created above and is no longer needed.
    unsafe { DeleteObject(region) };
    if result < 0 { Err(result) } else { Ok(()) }
}

/// Disables DWM transitions for a top-level window so later show and hide
/// changes are immediate. A failing call returns its HRESULT.
pub fn disable_window_transitions(hwnd: isize) -> Result<(), i32> {
    set_dwm_bool_attribute(hwnd, DWMWA_TRANSITIONS_FORCEDISABLED as u32, true)
}

/// Hides a top-level window from desktop composition so an unpresented first
/// frame is never shown. A failing call returns its HRESULT.
pub fn cloak_window(hwnd: isize) -> Result<(), i32> {
    set_cloaked(hwnd, true)
}

/// Reveals a window hidden by [`cloak_window`]. A failing call returns its
/// HRESULT.
pub fn uncloak_window(hwnd: isize) -> Result<(), i32> {
    set_cloaked(hwnd, false)
}

/// Brings a top-level window to the foreground and focuses it.
///
/// Tries [`SetForegroundWindow`] first. When Windows refuses it, briefly
/// attaches the calling thread's input queue to the foreground thread's queue
/// so the non-input calls are honoured. Returns `E_FAIL` when the window is
/// still not foreground after both attempts.
pub fn focus_window(hwnd: isize) -> Result<(), i32> {
    // SAFETY: `hwnd` is a live top-level window supplied by the caller.
    unsafe { SetForegroundWindow(hwnd) };
    if is_foreground(hwnd) {
        return Ok(());
    }

    // SAFETY: no pointers are involved; the call only reads the thread id.
    let current_thread = unsafe { GetCurrentThreadId() };
    let attachment = foreground_thread_id()
        .filter(|thread| *thread != current_thread)
        .filter(|thread| {
            // SAFETY: the call only links the two existing thread input
            // queues for the attach/detach sequence and dereferences no
            // pointer.
            unsafe { AttachThreadInput(current_thread, *thread, true.into()) != 0 }
        });
    // SAFETY: `hwnd` is a live top-level window supplied by the caller.
    unsafe { BringWindowToTop(hwnd) };
    // SAFETY: `hwnd` is a live top-level window supplied by the caller.
    unsafe { SetFocus(hwnd) };
    // SAFETY: `hwnd` is a live top-level window supplied by the caller.
    unsafe { SetForegroundWindow(hwnd) };
    if let Some(thread) = attachment {
        // SAFETY: detaches the input queues linked above.
        unsafe { AttachThreadInput(current_thread, thread, false.into()) };
    }

    if is_foreground(hwnd) {
        Ok(())
    } else {
        Err(E_FAIL)
    }
}

/// Shows a modal error box and blocks until the user dismisses it.
pub fn show_fatal_notice(text: &str) {
    let text: Vec<u16> = text.encode_utf16().chain(std::iter::once(0)).collect();
    // SAFETY: `text` and the static title are NUL-terminated UTF-16 buffers
    // that outlive the call, and a null owner is explicitly allowed.
    unsafe {
        MessageBoxW(
            0,
            text.as_ptr(),
            w!("Rappel"),
            MB_OK | MB_ICONERROR | MB_SETFOREGROUND,
        )
    };
}

fn is_foreground(hwnd: isize) -> bool {
    // SAFETY: no pointers are involved; the call only reads the current
    // foreground window handle.
    unsafe { GetForegroundWindow() == hwnd }
}

fn foreground_thread_id() -> Option<u32> {
    // SAFETY: no pointers are involved; the call only reads the current
    // foreground window handle.
    let foreground = unsafe { GetForegroundWindow() };
    if foreground == 0 {
        return None;
    }
    // SAFETY: `foreground` is a live window handle owned by another thread,
    // and a null process-id pointer is explicitly allowed when only the
    // thread id is needed.
    let thread = unsafe { GetWindowThreadProcessId(foreground, std::ptr::null_mut()) };
    (thread != 0).then_some(thread)
}

fn set_cloaked(hwnd: isize, cloaked: bool) -> Result<(), i32> {
    set_dwm_bool_attribute(hwnd, DWMWA_CLOAK as u32, cloaked)
}

fn set_dwm_bool_attribute(hwnd: isize, attribute: u32, enabled: bool) -> Result<(), i32> {
    let value = i32::from(enabled);
    // SAFETY: `hwnd` is a live top-level window and `value` is a BOOL, which is
    // what the DWM boolean attribute expects; the call reads one `i32` from the
    // pointer.
    let result = unsafe {
        DwmSetWindowAttribute(
            hwnd,
            attribute,
            (&raw const value).cast(),
            size_of::<i32>() as u32,
        )
    };
    if result < 0 { Err(result) } else { Ok(()) }
}
