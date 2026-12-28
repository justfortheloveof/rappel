//! Adapter boundary for the Windows clipboard and global-hotkey integration.
//!
//! OS-specific code is gated behind `target_os = "windows"` so this crate
//! builds on Linux. Policy stays in `rappel-core`.

#[cfg(any(target_os = "windows", test))]
mod clipboard;

#[cfg(any(target_os = "windows", test))]
mod keybind;

#[cfg(any(target_os = "windows", test))]
mod keybind_registrations;

#[cfg(target_os = "windows")]
mod monitor;

#[cfg(target_os = "windows")]
mod window;

#[cfg(target_os = "windows")]
pub use window::{
    cloak_window, disable_window_transitions, enable_transparent_background, focus_window,
    show_fatal_notice, uncloak_window,
};

#[cfg(target_os = "windows")]
use rappel_core::{
    CapturedContent, CursorMonitor, Keybind, KeybindChange, KeybindRegistration, NativeShell,
    RestoreOutcome, ShellError, SizeBudget, WakeSignal,
};

/// Shell that holds the Windows clipboard adapter and the global keybind.
#[derive(Default)]
pub struct WindowsShell {
    #[cfg(target_os = "windows")]
    clipboard: clipboard::Clipboard,
    #[cfg(target_os = "windows")]
    keybind_adapter: Option<keybind::KeybindAdapter>,
    #[cfg(target_os = "windows")]
    pending_keybind_registrations: keybind_registrations::KeybindRegistrationQueue,
}

impl WindowsShell {
    pub fn new() -> Self {
        Self::default()
    }
}

#[cfg(target_os = "windows")]
impl WindowsShell {
    /// Moves outcomes queued by the current adapter into the shell queue before
    /// a new start attempt replaces it, preserving chronological drain order.
    fn preserve_adapter_registrations(&mut self) {
        while let Some(outcome) = self
            .keybind_adapter
            .as_mut()
            .and_then(keybind::KeybindAdapter::try_take_keybind_registration)
        {
            self.pending_keybind_registrations.push(outcome);
        }
    }

    /// Creates the keybind manager and queues the saved combo's registration
    /// outcome for the drain.
    ///
    /// A manager-creation failure leaves no adapter and queues a failed
    /// outcome. A failed registration keeps the adapter and queues its failed
    /// outcome. The saved combo is never changed here.
    fn start_keybind_adapter(&mut self, saved: &Keybind) {
        self.preserve_adapter_registrations();
        match keybind::KeybindAdapter::start(saved) {
            Some(adapter) => self.keybind_adapter = Some(adapter),
            None => {
                self.keybind_adapter = None;
                self.pending_keybind_registrations
                    .push(KeybindRegistration::Failed);
            }
        }
    }
}

#[cfg(target_os = "windows")]
impl NativeShell for WindowsShell {
    /// Starts the monitor and clipboard owner threads.
    ///
    /// The budget is stored before the owner thread starts, so its first
    /// capture already reads the current value.
    fn start(&mut self, wake: WakeSignal, size_budget: SizeBudget) -> Result<(), ShellError> {
        self.clipboard.start(wake, size_budget)
    }

    /// Replaces the budget later captures read; no OS call happens here.
    fn set_size_budget(&self, size_budget: SizeBudget) {
        self.clipboard.set_size_budget(size_budget);
    }

    /// Queues a write for the clipboard owner; no OS call happens here.
    ///
    /// The queued write restores the content's retained Representations on the
    /// clipboard owner thread.
    fn write(&self, content: CapturedContent) -> Result<(), ShellError> {
        self.clipboard.write(content)
    }

    /// Takes one capture queued by the clipboard owner, if any.
    fn try_take_capture(&mut self) -> Option<CapturedContent> {
        self.clipboard.try_take_capture()
    }

    /// Takes one restore outcome queued by the clipboard owner, if any.
    fn try_take_restore_outcome(&mut self) -> Option<RestoreOutcome> {
        self.clipboard.try_take_restore_outcome()
    }

    /// Creates the keybind manager on this thread and queues the saved combo's
    /// registration outcome for [`Self::try_take_keybind_registration`].
    ///
    /// Call from the UI thread that pumps the win32 message loop: `global-hotkey`
    /// only receives `WM_HOTKEY` on the manager's creation thread. `saved` is
    /// supplied by the caller (`Keybind::default()` is `ctrl+alt+h`); the
    /// adapter never changes or discards it. Only a manager-creation failure
    /// leaves no adapter; a failed registration still has an adapter and
    /// queues its failed outcome. A later rebind retries creating the manager
    /// when none exists.
    fn start_keybind(&mut self, saved: &Keybind) {
        self.start_keybind_adapter(saved);
    }

    /// Applies a rebind by unregistering the active combo before registering
    /// the change's new combo (its previous combo is the fallback when nothing
    /// was bound), and queues the outcome for
    /// [`Self::try_take_keybind_registration`].
    ///
    /// When no adapter exists the rebind retries creating it with the new
    /// combo. At most one combo is ever active. The queued outcome only reports
    /// the OS call: it is not a promise that the keystroke will arrive, and a
    /// failure leaves the caller's saved combo untouched for a later attempt.
    fn rebind_keybind(&mut self, change: &KeybindChange) {
        if let Some(adapter) = self.keybind_adapter.as_mut() {
            adapter.rebind(&change.previous, &change.current);
            return;
        }
        self.start_keybind_adapter(&change.current);
    }

    /// Takes one queued keybind registration outcome, if any, in the order the
    /// registrations were attempted.
    fn try_take_keybind_registration(&mut self) -> Option<KeybindRegistration> {
        if let Some(outcome) = self.pending_keybind_registrations.try_take() {
            return Some(outcome);
        }
        self.keybind_adapter
            .as_mut()?
            .try_take_keybind_registration()
    }

    /// Takes one press of the active global keybind, if any.
    ///
    /// Poll this on the UI thread to summon the window or leave settings.
    /// An empty result is normal even after a successful registration.
    fn try_take_keybind(&self) -> bool {
        self.keybind_adapter
            .as_ref()
            .is_some_and(keybind::KeybindAdapter::try_take_keybind)
    }

    /// The cursor's monitor, read as a stateless query on the calling thread.
    fn cursor_monitor(&self) -> Option<CursorMonitor> {
        monitor::cursor_monitor()
    }

    /// Passes the focus-loss edge through unchanged; this shell has no
    /// platform-specific focus-loss deferral.
    fn take_focus_lost(&self, edge: bool) -> bool {
        edge
    }

    /// Always false: this shell has no workspace-change events.
    fn try_take_workspace_change(&self) -> bool {
        false
    }

    /// Always false: this shell has no window-exposure events.
    fn try_take_window_exposed(&self) -> bool {
        false
    }

    /// Always false: this shell has no window-concealment events.
    fn try_take_window_concealed(&self) -> bool {
        false
    }

    /// No-op: window visibility is a composition-root concern on Windows.
    fn summon(&mut self) {}

    /// No-op: window visibility is a composition-root concern on Windows.
    fn hide(&self) {}

    /// Stops both clipboard threads and releases the keybind. Subsequent calls are harmless.
    fn shutdown(&mut self) {
        self.keybind_adapter.take();
        self.clipboard.shutdown();
    }
}

#[cfg(all(test, target_os = "windows"))]
mod tests {
    use rappel_core::{
        CapturedContent, Keybind, KeybindChange, NativeShell, ShellError, SizeBudget,
    };

    use super::WindowsShell;

    fn keybind_change() -> KeybindChange {
        KeybindChange {
            previous: Keybind::default(),
            current: Keybind::default(),
        }
    }

    #[test]
    fn start_keybind_queues_one_outcome_that_drains_empty() {
        let mut shell = WindowsShell::new();

        shell.start_keybind(&Keybind::default());

        assert!(shell.try_take_keybind_registration().is_some());
        assert_eq!(shell.try_take_keybind_registration(), None);
        shell.shutdown();
    }

    #[test]
    fn repeated_start_keybind_queues_one_outcome_per_attempt() {
        let mut shell = WindowsShell::new();

        shell.start_keybind(&Keybind::default());
        shell.start_keybind(&Keybind::default());

        assert!(shell.try_take_keybind_registration().is_some());
        assert!(shell.try_take_keybind_registration().is_some());
        assert_eq!(shell.try_take_keybind_registration(), None);
        shell.shutdown();
    }

    #[test]
    fn rebind_keybind_queues_one_outcome_that_drains_empty() {
        let mut shell = WindowsShell::new();

        shell.rebind_keybind(&keybind_change());

        assert!(shell.try_take_keybind_registration().is_some());
        assert_eq!(shell.try_take_keybind_registration(), None);
        shell.shutdown();
    }

    #[test]
    fn unstarted_shell_has_no_drains() {
        let mut shell = WindowsShell::new();

        assert_eq!(shell.try_take_capture(), None);
        assert_eq!(shell.try_take_restore_outcome(), None);
        assert_eq!(shell.try_take_keybind_registration(), None);
        assert!(!shell.try_take_keybind());
    }

    #[test]
    fn unstarted_write_is_stopped() {
        let shell = WindowsShell::new();

        assert_eq!(
            shell.write(CapturedContent::text("text")),
            Err(ShellError::Stopped)
        );
    }

    #[test]
    fn absent_os_edges_are_neutral() {
        let mut shell = WindowsShell::new();

        shell.set_size_budget(SizeBudget::default());
        shell.summon();
        shell.hide();

        assert!(shell.take_focus_lost(true));
        assert!(!shell.take_focus_lost(false));
        assert!(!shell.try_take_workspace_change());
        assert!(!shell.try_take_window_exposed());
        assert!(!shell.try_take_window_concealed());
        shell.shutdown();
    }
}
