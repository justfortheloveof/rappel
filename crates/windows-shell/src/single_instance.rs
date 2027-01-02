//! Single-instance guard backed by a session-local named mutex.
//!
//! Existence of the named mutex is the signal, not thread ownership: the
//! guard never owns the mutex, and closing its handle on drop lets the object
//! disappear when the last handle closes.

use std::fmt;
use std::io;

use windows_sys::Win32::Foundation::{CloseHandle, ERROR_ALREADY_EXISTS, GetLastError, HANDLE};
use windows_sys::Win32::System::Threading::CreateMutexW;
use windows_sys::core::PCWSTR;
use windows_sys::w;

#[allow(dead_code)]
const GUARD_MUTEX_NAME: &str = "Local\\Rappel.SingleInstance";
const CREATE_ACTION: &str = "single-instance mutex could not be created";

/// Holds the open mutex handle for the process lifetime.
pub struct SingleInstanceGuard {
    handle: HANDLE,
}

/// Outcome of attempting to acquire the single-instance guard.
pub enum GuardAcquisition {
    Acquired(SingleInstanceGuard),
    AlreadyRunning,
    Failed(SingleInstanceError),
}

/// A content-free guard acquisition failure.
#[derive(Debug)]
pub struct SingleInstanceError {
    action: &'static str,
    source: io::Error,
}

impl SingleInstanceError {
    fn new(action: &'static str, source: io::Error) -> Self {
        Self { action, source }
    }
}

impl fmt::Display for SingleInstanceError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "{}: {}", self.action, self.source)
    }
}

impl std::error::Error for SingleInstanceError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        Some(&self.source)
    }
}

impl Drop for SingleInstanceGuard {
    fn drop(&mut self) {
        if self.handle != 0 {
            // SAFETY: `self.handle` is a non-zero mutex handle owned by the guard.
            unsafe { CloseHandle(self.handle) };
        }
    }
}

/// Acquires the production single-instance guard.
pub fn acquire() -> GuardAcquisition {
    acquire_mutex(w!("Local\\Rappel.SingleInstance"))
}

/// Acquires the single-instance guard under the given full mutex name.
pub fn acquire_named(name: &str) -> GuardAcquisition {
    let mut name_utf16: Vec<u16> = name.encode_utf16().collect();
    name_utf16.push(0);
    acquire_mutex(name_utf16.as_ptr())
}

fn acquire_mutex(name: PCWSTR) -> GuardAcquisition {
    // SAFETY: `name` points at a NUL-terminated UTF-16 string valid for the call.
    let handle = unsafe { CreateMutexW(std::ptr::null(), 0, name) };
    // SAFETY: reading the calling thread's last-error code immediately after
    // `CreateMutexW` before any other call can overwrite it.
    let last_error = unsafe { GetLastError() };

    if handle == 0 {
        return GuardAcquisition::Failed(SingleInstanceError::new(
            CREATE_ACTION,
            io::Error::from_raw_os_error(last_error as i32),
        ));
    }

    if last_error == ERROR_ALREADY_EXISTS {
        // SAFETY: `handle` is a valid handle to the existing mutex and is closed
        // immediately; the result is intentionally ignored.
        unsafe { CloseHandle(handle) };
        return GuardAcquisition::AlreadyRunning;
    }

    GuardAcquisition::Acquired(SingleInstanceGuard { handle })
}
