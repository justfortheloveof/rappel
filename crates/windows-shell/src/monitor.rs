//! The monitor holding the mouse cursor, read straight from Win32.
//!
//! Four stateless calls, no adapter state and no thread affinity. All values
//! are unscaled physical pixels in the virtual-screen space: the process is
//! Per-Monitor-V2 DPI aware, so neither the rect nor the DPI is scaled.

use rappel_core::{CursorMonitor, WorkArea};
use windows_sys::Win32::Foundation::{POINT, RECT};
use windows_sys::Win32::Graphics::Gdi::{
    GetMonitorInfoW, HMONITOR, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromPoint,
};
use windows_sys::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};
use windows_sys::Win32::UI::WindowsAndMessaging::GetCursorPos;

/// The cursor's monitor: its taskbar-free work area and effective-DPI scale.
///
/// Any failed or empty read yields `None` — there is no logging and no fallback
/// position.
pub fn cursor_monitor() -> Option<CursorMonitor> {
    let point = cursor_position()?;
    let monitor = containing_monitor(point)?;
    let work_area = monitor_work_area(monitor)?;
    let scale_factor = monitor_scale(monitor)?;
    Some(CursorMonitor {
        work_area,
        scale_factor,
    })
}

fn cursor_position() -> Option<POINT> {
    let mut point = POINT { x: 0, y: 0 };
    // SAFETY: `point` is a valid, writable out-parameter; `GetCursorPos` only
    // writes to it and never reads uninitialized memory.
    let ok = unsafe { GetCursorPos(&mut point) };
    (ok != 0).then_some(point)
}

fn containing_monitor(point: POINT) -> Option<HMONITOR> {
    // `MONITOR_DEFAULTTONEAREST` resolves a live cursor to a monitor.
    // SAFETY: `point` is a plain value and the call has no out-parameters.
    let monitor = unsafe { MonitorFromPoint(point, MONITOR_DEFAULTTONEAREST) };
    (monitor != 0).then_some(monitor)
}

fn monitor_work_area(monitor: HMONITOR) -> Option<WorkArea> {
    // SAFETY: `MONITORINFO` is a POD struct, so the all-zero bit pattern is
    // valid; `cbSize` is set before the call as the API requires.
    let mut info: MONITORINFO = unsafe { std::mem::zeroed() };
    info.cbSize = std::mem::size_of::<MONITORINFO>() as u32;
    // SAFETY: `info` is initialized with its required `cbSize` and is a valid
    // out-parameter for the lifetime of the call.
    let ok = unsafe { GetMonitorInfoW(monitor, &mut info) };
    if ok == 0 {
        return None;
    }
    work_area_from(info.rcWork)
}

fn work_area_from(rect: RECT) -> Option<WorkArea> {
    if rect.right <= rect.left || rect.bottom <= rect.top {
        return None;
    }
    Some(WorkArea {
        left: rect.left as f64,
        top: rect.top as f64,
        right: rect.right as f64,
        bottom: rect.bottom as f64,
    })
}

fn monitor_scale(monitor: HMONITOR) -> Option<f64> {
    let mut dpi_x = 0u32;
    let mut dpi_y = 0u32;
    // SAFETY: both out-parameters are initialized, writable `u32`s; only
    // `dpi_x` is needed, but the API requires both.
    let result = unsafe { GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut dpi_x, &mut dpi_y) };
    (result >= 0).then_some(dpi_x as f64 / 96.0)
}
