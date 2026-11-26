//! Adapter boundary for the Windows clipboard and global-hotkey integration.
//!
//! OS-specific code is gated behind `target_os = "windows"` so this crate
//! builds on Linux. Policy stays in `rappel-core`.

use std::fmt;
use std::sync::Arc;
use std::time::Instant;

use rappel_core::{Capture, ClipboardWrite, RecencyTime, Settings};

#[cfg(any(target_os = "windows", test))]
mod echo;

#[cfg(target_os = "windows")]
mod hotkey;

#[cfg(target_os = "windows")]
mod platform;

#[cfg(target_os = "windows")]
use rappel_core::{Hotkey, HotkeyRegistration};

/// Supplies the recency origin for captures, shared with the UI by the caller.
///
/// The core never reads a clock; passing a function lets one origin serve every
/// capture and selection in a run.
pub type Clock = Arc<dyn Fn() -> RecencyTime + Send + Sync>;

/// Wakes the UI thread after a capture is queued from the clipboard thread.
pub type WakeSignal = Arc<dyn Fn() + Send + Sync>;

/// Builds a clock from one origin so captures and selections share a timeline.
pub fn clock_since(origin: Instant) -> Clock {
    let origin = Arc::new(origin);
    Arc::new(move || RecencyTime::new(origin.elapsed()))
}

/// A write staged by the UI for the clipboard owner to perform.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ClipboardWriteRequest {
    pub text: String,
    pub kind: ClipboardWrite,
}

impl ClipboardWriteRequest {
    pub fn new(text: impl Into<String>, kind: ClipboardWrite) -> Self {
        Self {
            text: text.into(),
            kind,
        }
    }
}

/// Plain text observed on the clipboard, ready for core capture.
///
/// Converting to [`Capture`] hands the value to the policy that owns dedup and
/// lazy limit enforcement.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ClipboardCapture {
    pub text: String,
    pub recency: RecencyTime,
}

impl From<ClipboardCapture> for Capture {
    fn from(capture: ClipboardCapture) -> Self {
        Self::new(capture.text, capture.recency)
    }
}

/// Failure to start or use the clipboard adapter.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ClipboardError {
    Monitor(String),
    Clipboard(String),
    Stopped,
}

impl fmt::Display for ClipboardError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Monitor(message) => write!(f, "clipboard monitor: {message}"),
            Self::Clipboard(message) => write!(f, "clipboard owner: {message}"),
            Self::Stopped => f.write_str("clipboard adapter is not running"),
        }
    }
}

impl std::error::Error for ClipboardError {}

/// Shell that holds the Windows clipboard adapter and its policy inputs.
pub struct WindowsShell {
    settings: Settings,
    clock: Clock,
    #[cfg(target_os = "windows")]
    adapter: Option<platform::ClipboardAdapter>,
    #[cfg(target_os = "windows")]
    hotkey_adapter: Option<hotkey::HotkeyAdapter>,
}

impl WindowsShell {
    pub fn new(settings: Settings, clock: Clock) -> Self {
        Self {
            settings,
            clock,
            #[cfg(target_os = "windows")]
            adapter: None,
            #[cfg(target_os = "windows")]
            hotkey_adapter: None,
        }
    }

    pub fn settings(&self) -> &Settings {
        &self.settings
    }

    pub fn clock(&self) -> &Clock {
        &self.clock
    }
}

#[cfg(target_os = "windows")]
impl WindowsShell {
    /// Starts the monitor and clipboard owner threads.
    pub fn start(&mut self, wake: WakeSignal) -> Result<(), ClipboardError> {
        self.adapter = Some(platform::ClipboardAdapter::start(
            Arc::clone(&self.clock),
            wake,
        )?);
        Ok(())
    }

    /// Queues a write for the clipboard owner; no OS call happens here.
    pub fn write(&self, request: ClipboardWriteRequest) -> Result<(), ClipboardError> {
        match &self.adapter {
            Some(adapter) => adapter.write(request),
            None => Err(ClipboardError::Stopped),
        }
    }

    /// Takes one capture queued by the clipboard owner, if any.
    pub fn try_take_capture(&mut self) -> Option<ClipboardCapture> {
        self.adapter.as_mut()?.try_take_capture()
    }

    /// Creates the hotkey manager on this thread and registers the saved combo.
    ///
    /// Call from the UI thread that pumps the win32 message loop: `global-hotkey`
    /// only receives `WM_HOTKEY` on the manager's creation thread. `saved` is
    /// supplied by the caller (`Hotkey::default()` is `alt+backquote`); the
    /// adapter never changes or discards it. A failed registration is retried
    /// on the next launch or rebind.
    pub fn start_hotkey(&mut self, saved: &Hotkey) -> HotkeyRegistration {
        let (adapter, registration) = hotkey::HotkeyAdapter::start(saved);
        self.hotkey_adapter = adapter;
        registration
    }

    /// Applies a rebind by unregistering the active combo before registering
    /// `current` (`previous` is the fallback when nothing was bound).
    ///
    /// At most one combo is ever active. The result only reports the OS call:
    /// it is not a promise that the keystroke will arrive, and a failure leaves
    /// the caller's saved combo untouched for a later attempt.
    pub fn rebind_hotkey(&mut self, previous: &Hotkey, current: &Hotkey) -> HotkeyRegistration {
        if let Some(adapter) = self.hotkey_adapter.as_mut() {
            return adapter.rebind(previous, current);
        }
        self.start_hotkey(current)
    }

    /// Takes one press of the active global hotkey, if any.
    ///
    /// Poll this on the UI thread to summon the window or leave settings.
    /// An empty result is normal even after a successful registration.
    pub fn try_take_hotkey(&self) -> bool {
        self.hotkey_adapter
            .as_ref()
            .is_some_and(hotkey::HotkeyAdapter::try_take_hotkey)
    }

    /// Stops both clipboard threads and releases the hotkey. Subsequent calls are harmless.
    pub fn shutdown(&mut self) {
        self.hotkey_adapter.take();
        self.adapter.take();
    }
}
