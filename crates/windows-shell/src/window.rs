//! Per-pixel transparent composition for a top-level window.

use windows_sys::Win32::Foundation::E_OUTOFMEMORY;
use windows_sys::Win32::Graphics::Dwm::{
    DWM_BB_BLURREGION, DWM_BB_ENABLE, DWM_BLURBEHIND, DwmEnableBlurBehindWindow,
};
use windows_sys::Win32::Graphics::Gdi::{CreateRectRgn, DeleteObject};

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
