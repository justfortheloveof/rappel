//! Adapter boundary for the Linux clipboard and global-keybind integration.
//!
//! Policy stays in `rappel-core`. The clipboard watcher, its echo guard and
//! the shell translations live here; OS-specific code is gated behind
//! `target_os = "linux"` so the pure seams also build on other hosts.

use std::fmt;
use std::sync::Arc;

#[cfg(any(target_os = "linux", test))]
mod echo;

#[cfg(target_os = "linux")]
mod platform;

#[cfg(any(target_os = "linux", test))]
mod translate;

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

/// Shell that holds the Linux clipboard watcher and the global keybind.
#[derive(Default)]
pub struct LinuxShell {
    #[cfg(target_os = "linux")]
    adapter: Option<platform::ClipboardAdapter>,
}

impl LinuxShell {
    pub fn new() -> Self {
        Self::default()
    }
}

#[cfg(target_os = "linux")]
impl LinuxShell {
    /// Starts the clipboard watcher. The watcher is created on this thread so
    /// a failure (for example, no Wayland socket) reaches the caller; a second
    /// call on a running shell is harmless.
    pub fn start(&mut self, wake: WakeSignal) -> Result<(), ShellError> {
        if self.adapter.is_some() {
            return Ok(());
        }
        self.adapter = Some(platform::ClipboardAdapter::start(wake)?);
        Ok(())
    }

    /// Sends text to the clipboard owner and waits for its result. Writes on an
    /// unstarted or stopped shell are errors, never silent no-ops.
    pub fn write(&self, text: String) -> Result<(), ShellError> {
        match &self.adapter {
            Some(adapter) => adapter.write(text),
            None => Err(ShellError::Write(
                "clipboard adapter is not running".to_owned(),
            )),
        }
    }

    /// Takes one capture queued by the clipboard watcher, if any.
    pub fn try_take_capture(&mut self) -> Option<String> {
        self.adapter.as_mut()?.try_take_capture()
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

    /// Stops the clipboard threads. Subsequent calls are harmless.
    pub fn shutdown(&mut self) {
        self.adapter.take();
    }
}

#[cfg(all(test, target_os = "linux"))]
mod shell_contract {
    use std::sync::Arc;

    use rappel_core::{Keybind, KeybindChange, KeybindRegistration};

    use super::{LinuxShell, ShellError, WakeSignal};

    fn noop_wake() -> WakeSignal {
        Arc::new(|| {})
    }

    #[test]
    fn start_is_safe_to_repeat_and_shutdown_is_idempotent() {
        let mut shell = LinuxShell::new();
        // Headless CI has no Wayland socket, so startup may legitimately fail.
        // Neither a repeated start nor a repeated shutdown may panic.
        let started = shell.start(noop_wake());
        let _ = shell.start(noop_wake());
        shell.shutdown();
        shell.shutdown();

        if started.is_err() {
            assert!(matches!(
                shell.write("text".into()),
                Err(ShellError::Write(_))
            ));
        }
    }

    #[test]
    fn write_on_an_unstarted_or_stopped_shell_is_an_error() {
        let shell = LinuxShell::new();
        assert!(matches!(
            shell.write("text".into()),
            Err(ShellError::Write(_))
        ));

        let mut shell = LinuxShell::new();
        let _ = shell.start(noop_wake());
        shell.shutdown();
        assert!(matches!(
            shell.write("text".into()),
            Err(ShellError::Write(_))
        ));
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
    fn summon_and_hide_are_callable() {
        let mut shell = LinuxShell::new();
        shell.summon();
        shell.hide();
        shell.shutdown();
    }
}
