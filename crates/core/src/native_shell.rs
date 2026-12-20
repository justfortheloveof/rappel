//! The port between the composition root and each platform's native shell.

use std::error::Error;
use std::fmt::{self, Display, Formatter};
use std::sync::Arc;

use crate::content::CapturedContent;
use crate::keybind::{Keybind, KeybindRegistration};
use crate::placement::CursorMonitor;
use crate::restore::RestoreOutcome;
use crate::settings::SizeBudget;
use crate::settings_keeper::KeybindChange;

/// Requests that the interface repaint, used by native services to wake it.
pub type WakeSignal = Arc<dyn Fn() + Send + Sync>;

/// The operating-system boundary the composition root drives.
///
/// Each platform shell implements this port so the app can run one frame path
/// without per-platform branches. Operations a platform does not have answer
/// neutrally through the port. The trait is object-safe, though production and
/// tests use generic dispatch.
pub trait NativeShell: 'static {
    /// Starts the native services and wakes the interface through `wake`.
    fn start(&mut self, wake: WakeSignal, size_budget: SizeBudget) -> Result<(), ShellError>;

    /// Applies the current History byte limit to subsequent captures.
    fn set_size_budget(&self, size_budget: SizeBudget);

    /// Writes `content` back to the clipboard.
    fn write(&self, content: CapturedContent) -> Result<(), ShellError>;

    /// Drains one clipboard capture, if one is waiting.
    fn try_take_capture(&mut self) -> Option<CapturedContent>;

    /// Drains one Restore outcome, if one is waiting.
    fn try_take_restore_outcome(&mut self) -> Option<RestoreOutcome>;

    /// Starts global keybind registration for the saved combination.
    fn start_keybind(&mut self, saved: &Keybind);

    /// Rebinds the global keybind to `change`.
    fn rebind_keybind(&mut self, change: &KeybindChange);

    /// Drains one keybind registration outcome, if one is waiting.
    fn try_take_keybind_registration(&mut self) -> Option<KeybindRegistration>;

    /// Reports whether the global keybind was pressed since the last call.
    fn try_take_keybind(&self) -> bool;

    /// Returns the monitor containing the mouse cursor, when the platform knows.
    fn cursor_monitor(&self) -> Option<CursorMonitor>;

    /// Passes the observed focus-loss edge through and reports whether focus
    /// was lost.
    fn take_focus_lost(&self, edge: bool) -> bool;

    /// Reports whether the workspace changed since the last call.
    fn try_take_workspace_change(&self) -> bool;

    /// Reports whether the window was exposed since the last call.
    fn try_take_window_exposed(&self) -> bool;

    /// Reports whether the window was concealed since the last call.
    fn try_take_window_concealed(&self) -> bool;

    /// Summons and focuses the main window.
    fn summon(&mut self);

    /// Hides the main window.
    fn hide(&self);

    /// Idempotently stops threads and native resources.
    fn shutdown(&mut self);
}

/// A failure reported by a native shell adapter.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ShellError {
    /// The clipboard monitor could not start or continue.
    Monitor(String),
    /// A clipboard write could not be performed.
    Write(String),
    /// A compositor IPC call failed.
    Ipc(String),
    /// Global keybind registration failed.
    Keybind(String),
    /// The clipboard adapter is not running.
    Stopped,
}

impl Display for ShellError {
    fn fmt(&self, formatter: &mut Formatter<'_>) -> fmt::Result {
        match self {
            Self::Monitor(message) => write!(formatter, "clipboard monitor: {message}"),
            Self::Write(message) => write!(formatter, "clipboard write: {message}"),
            Self::Ipc(message) => write!(formatter, "compositor ipc: {message}"),
            Self::Keybind(message) => write!(formatter, "global keybind: {message}"),
            Self::Stopped => formatter.write_str("clipboard adapter is not running"),
        }
    }
}

impl Error for ShellError {}

#[cfg(test)]
mod tests {
    use super::{NativeShell, ShellError};

    #[test]
    fn native_shell_remains_object_safe() {
        let _: Option<&dyn NativeShell> = None;
    }

    #[test]
    fn shell_error_display_renders_monitor_detail() {
        assert_eq!(
            ShellError::Monitor("no watcher".to_string()).to_string(),
            "clipboard monitor: no watcher"
        );
    }

    #[test]
    fn shell_error_display_renders_write_detail() {
        assert_eq!(
            ShellError::Write("owner stopped".to_string()).to_string(),
            "clipboard write: owner stopped"
        );
    }

    #[test]
    fn shell_error_display_renders_ipc_detail() {
        assert_eq!(
            ShellError::Ipc("malformed reply".to_string()).to_string(),
            "compositor ipc: malformed reply"
        );
    }

    #[test]
    fn shell_error_display_renders_keybind_detail() {
        assert_eq!(
            ShellError::Keybind("timed out".to_string()).to_string(),
            "global keybind: timed out"
        );
    }

    #[test]
    fn shell_error_display_renders_stopped() {
        assert_eq!(
            ShellError::Stopped.to_string(),
            "clipboard adapter is not running"
        );
    }
}
