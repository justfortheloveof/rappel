//! Adapter boundary for the Linux clipboard and global-keybind integration.
//!
//! Mirrors the `windows-shell` method surface; every body is a stub until the
//! Wayland adapters land. Policy stays in `rappel-core`.

use std::fmt;
use std::sync::Arc;

#[cfg(target_os = "linux")]
use rappel_core::{Keybind, KeybindChange, KeybindRegistration};

/// Wakes the UI thread after a capture is queued from a background thread.
pub type WakeSignal = Arc<dyn Fn() + Send + Sync>;

/// Failure to start or use the clipboard watcher, a clipboard write, or the
/// compositor IPC channel.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ShellError {
    Watcher(String),
    Write(String),
    Ipc(String),
}

impl fmt::Display for ShellError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Watcher(message) => write!(f, "clipboard watcher: {message}"),
            Self::Write(message) => write!(f, "clipboard write: {message}"),
            Self::Ipc(message) => write!(f, "compositor ipc: {message}"),
        }
    }
}

impl std::error::Error for ShellError {}

/// Shell that will hold the Linux clipboard watcher and the global keybind.
#[derive(Default)]
pub struct LinuxShell;

#[cfg(target_os = "linux")]
impl LinuxShell {
    /// Starts the clipboard watcher and the keybind connection. Stub: no
    /// threads and no connections yet.
    pub fn start(&mut self, _wake: WakeSignal) -> Result<(), ShellError> {
        Ok(())
    }

    /// Queues a write for the clipboard owner. Stub: no write happens.
    pub fn write(&self, _text: String) -> Result<(), ShellError> {
        Ok(())
    }

    /// Takes one capture queued by the clipboard watcher, if any.
    /// Stub: never any.
    pub fn try_take_capture(&mut self) -> Option<String> {
        None
    }

    /// Registers the saved combo. Stub: always reports failure, so the shared
    /// settings flow marks the required field until the real adapter lands.
    pub fn start_keybind(&mut self, _saved: &Keybind) -> KeybindRegistration {
        KeybindRegistration::Failed
    }

    /// Applies a rebind by unregistering the active combo and registering the
    /// change's new combo. Stub: always reports failure.
    pub fn rebind_keybind(&mut self, _change: &KeybindChange) -> KeybindRegistration {
        KeybindRegistration::Failed
    }

    /// Takes one press of the active global keybind, if any.
    /// Stub: never any.
    pub fn try_take_keybind(&self) -> bool {
        false
    }

    /// The cursor's monitor. Stub: none, so the UI skips repositioning.
    pub fn cursor_monitor(&self) -> Option<rappel_core::CursorMonitor> {
        None
    }

    /// Shows and focuses the window. Stub: no-op.
    pub fn summon(&self) {}

    /// Hides the window. Stub: no-op.
    pub fn hide(&self) {}

    /// Stops the clipboard watcher and releases the keybind. Subsequent calls
    /// are harmless. Stub: no-op.
    pub fn shutdown(&mut self) {}
}

impl LinuxShell {
    pub fn new() -> Self {
        Self
    }
}

#[cfg(all(test, target_os = "linux"))]
mod stub_contract {
    use std::sync::Arc;

    use rappel_core::{Keybind, KeybindChange, KeybindRegistration};

    use super::{LinuxShell, WakeSignal};

    fn noop_wake() -> WakeSignal {
        Arc::new(|| {})
    }

    #[test]
    fn start_accepts_a_wake_signal() {
        let mut shell = LinuxShell::new();
        assert!(shell.start(noop_wake()).is_ok());
    }

    #[test]
    fn no_capture_or_keybind_press_is_ever_reported() {
        let mut shell = LinuxShell::new();
        assert_eq!(shell.try_take_capture(), None);
        assert!(!shell.try_take_keybind());
    }

    #[test]
    fn cursor_monitor_is_absent_so_the_ui_skips_repositioning() {
        assert_eq!(LinuxShell::new().cursor_monitor(), None);
    }

    #[test]
    fn keybind_registration_reports_failure_so_the_required_flow_fires() {
        let mut shell = LinuxShell::new();
        assert_eq!(
            shell.start_keybind(&Keybind::default()),
            KeybindRegistration::Failed
        );
        let change = KeybindChange {
            previous: Keybind::default(),
            current: Keybind::default(),
        };
        assert_eq!(shell.rebind_keybind(&change), KeybindRegistration::Failed);
    }

    #[test]
    fn write_summon_hide_and_shutdown_are_callable_no_ops() {
        let mut shell = LinuxShell::new();
        assert!(shell.write("text".to_string()).is_ok());
        shell.summon();
        shell.hide();
        shell.shutdown();
    }
}
