//! Adapter boundary for the Windows clipboard and global-hotkey integration.
//!
//! OS-specific code is gated behind `target_os = "windows"` so this crate
//! builds on Linux. Policy stays in `rappel-core`.

use std::fmt;
use std::sync::Arc;

#[cfg(any(target_os = "windows", test))]
mod budget;

#[cfg(any(target_os = "windows", test))]
mod capture_policy;

#[cfg(any(target_os = "windows", test))]
mod echo;

#[cfg(target_os = "windows")]
mod keybind;

#[cfg(target_os = "windows")]
mod monitor;

#[cfg(target_os = "windows")]
mod platform;

#[cfg(any(target_os = "windows", test))]
mod restore;

#[cfg(target_os = "windows")]
mod win32_source;

#[cfg(target_os = "windows")]
use rappel_core::{CapturedContent, Keybind, KeybindChange, KeybindRegistration, SizeBudget};

/// Wakes the UI thread after a capture is queued from the clipboard thread.
pub type WakeSignal = Arc<dyn Fn() + Send + Sync>;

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

/// Shell that holds the Windows clipboard adapter and the global keybind.
#[derive(Default)]
pub struct WindowsShell {
    #[cfg(target_os = "windows")]
    adapter: Option<platform::ClipboardAdapter>,
    #[cfg(target_os = "windows")]
    budget: budget::SharedSizeBudget,
    #[cfg(target_os = "windows")]
    keybind_adapter: Option<keybind::KeybindAdapter>,
}

impl WindowsShell {
    pub fn new() -> Self {
        Self::default()
    }
}

#[cfg(target_os = "windows")]
impl WindowsShell {
    /// The cursor's monitor, read as a stateless query on the calling thread.
    pub fn cursor_monitor(&self) -> Option<rappel_core::CursorMonitor> {
        monitor::cursor_monitor()
    }

    /// Starts the monitor and clipboard owner threads.
    ///
    /// The budget is stored before the owner thread starts, so its first
    /// capture already reads the current value.
    pub fn start(
        &mut self,
        wake: WakeSignal,
        size_budget: SizeBudget,
    ) -> Result<(), ClipboardError> {
        self.budget.set(size_budget);
        self.adapter = Some(platform::ClipboardAdapter::start(
            wake,
            self.budget.clone(),
        )?);
        Ok(())
    }

    /// Replaces the budget later captures read; no OS call happens here.
    pub fn set_size_budget(&self, size_budget: SizeBudget) {
        self.budget.set(size_budget);
    }

    /// Queues a write for the clipboard owner; no OS call happens here.
    ///
    /// The queued write restores the content's retained Representations on the
    /// clipboard owner thread.
    pub fn write(&self, content: CapturedContent) -> Result<(), ClipboardError> {
        match &self.adapter {
            Some(adapter) => adapter.write(content),
            None => Err(ClipboardError::Stopped),
        }
    }

    /// Takes one capture queued by the clipboard owner, if any.
    pub fn try_take_capture(&mut self) -> Option<rappel_core::CapturedContent> {
        self.adapter.as_mut()?.try_take_capture()
    }

    /// Takes one restore outcome queued by the clipboard owner, if any.
    pub fn try_take_restore_outcome(&mut self) -> Option<rappel_core::RestoreOutcome> {
        self.adapter.as_mut()?.try_take_restore_outcome()
    }

    /// Creates the keybind manager on this thread and registers the saved combo.
    ///
    /// Call from the UI thread that pumps the win32 message loop: `global-hotkey`
    /// only receives `WM_HOTKEY` on the manager's creation thread. `saved` is
    /// supplied by the caller (`Keybind::default()` is `alt+backquote`); the
    /// adapter never changes or discards it. A failed registration is retried
    /// on the next launch or rebind.
    pub fn start_keybind(&mut self, saved: &Keybind) -> KeybindRegistration {
        let (adapter, registration) = keybind::KeybindAdapter::start(saved);
        self.keybind_adapter = adapter;
        registration
    }

    /// Applies a rebind by unregistering the active combo before registering
    /// the change's new combo (its previous combo is the fallback when nothing
    /// was bound).
    ///
    /// At most one combo is ever active. The result only reports the OS call:
    /// it is not a promise that the keystroke will arrive, and a failure leaves
    /// the caller's saved combo untouched for a later attempt.
    pub fn rebind_keybind(&mut self, change: &KeybindChange) -> KeybindRegistration {
        if let Some(adapter) = self.keybind_adapter.as_mut() {
            return adapter.rebind(&change.previous, &change.current);
        }
        self.start_keybind(&change.current)
    }

    /// Takes one press of the active global keybind, if any.
    ///
    /// Poll this on the UI thread to summon the window or leave settings.
    /// An empty result is normal even after a successful registration.
    pub fn try_take_keybind(&self) -> bool {
        self.keybind_adapter
            .as_ref()
            .is_some_and(keybind::KeybindAdapter::try_take_keybind)
    }

    /// Stops both clipboard threads and releases the keybind. Subsequent calls are harmless.
    pub fn shutdown(&mut self) {
        self.keybind_adapter.take();
        self.adapter.take();
    }
}
