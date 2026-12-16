//! Adapter boundary for the Linux clipboard and global-keybind integration.
//!
//! Policy stays in `rappel-core`. The clipboard watcher, its echo guard, the
//! shell translations and the keybind adapter live here; OS-specific code is
//! gated behind `target_os = "linux"` so the pure seams also build on other
//! hosts.

use std::fmt;
use std::sync::Arc;

#[cfg(target_os = "linux")]
use std::time::Instant;

#[cfg(any(target_os = "linux", test))]
mod echo;

#[cfg(target_os = "linux")]
mod churn_guard;

#[cfg(target_os = "linux")]
mod focus_confirm;

#[cfg(any(target_os = "linux", test))]
mod ipc;

#[cfg(target_os = "linux")]
mod ipc_runtime;

#[cfg(target_os = "linux")]
mod keybind;

#[cfg(target_os = "linux")]
mod keybind_session;

#[cfg(target_os = "linux")]
mod platform;

#[cfg(any(target_os = "linux", test))]
mod translate;

#[cfg(target_os = "linux")]
mod vicinae;

#[cfg(target_os = "linux")]
mod workspace_watch;

#[cfg(target_os = "linux")]
use rappel_core::{CapturedContent, Keybind, KeybindChange, KeybindRegistration, SizeBudget};

#[cfg(target_os = "linux")]
use churn_guard::{
    FocusEdgeAction, churn_guard_is_active, judge_focus_edge, summon_churn_guard_deadline,
};

/// Wakes the UI thread after a capture is queued from a background thread.
pub type WakeSignal = Arc<dyn Fn() + Send + Sync>;

/// Failure to start or use the clipboard watcher, a clipboard write, the
/// compositor IPC channel, or the global keybind adapter.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ShellError {
    Watcher(String),
    Write(String),
    Ipc(String),
    Keybind(String),
}

impl fmt::Display for ShellError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Watcher(message) => write!(f, "clipboard watcher: {message}"),
            Self::Write(message) => write!(f, "clipboard write: {message}"),
            Self::Ipc(message) => write!(f, "compositor ipc: {message}"),
            Self::Keybind(message) => write!(f, "global keybind: {message}"),
        }
    }
}

impl std::error::Error for ShellError {}

/// Shell that holds the Linux clipboard watcher and the global keybind.
pub struct LinuxShell {
    #[cfg(target_os = "linux")]
    adapter: Option<platform::ClipboardAdapter>,
    /// The keybind adapter, spawned on the first keybind registration.
    #[cfg(target_os = "linux")]
    keybind: Option<keybind::KeybindAdapter>,
    /// The wake signal from `start`, re-used by the keybind thread so a press
    /// repaints without waiting for the next frame.
    #[cfg(target_os = "linux")]
    wake: Option<WakeSignal>,
    /// The Hyprland IPC gate, read from the environment at construction.
    #[cfg(target_os = "linux")]
    hyprland: ipc::IpcAvailability,
    /// The deadline and reply ceiling each Hyprland operation runs under.
    #[cfg(target_os = "linux")]
    ipc_limits: ipc_runtime::IpcLimits,
    /// The visibility worker, started at construction when the gate is
    /// Available: hide and summon submit a step and return immediately.
    #[cfg(target_os = "linux")]
    visibility_worker: Option<ipc_runtime::VisibilityWorker>,
    /// The workspace watcher, spawned on `start` when the gate is Available:
    /// it raises the pending workspace-change signal on the Hyprland
    /// workspace events; the watcher module documents why the signal exists.
    #[cfg(target_os = "linux")]
    workspace_watch: Option<workspace_watch::WorkspaceWatcher>,
    /// The post-summon focus-loss confirmation: the one-shot verdict, the
    /// in-flight slot and the stop flag behind the confirmation methods; the
    /// module documents why the verdict exists.
    #[cfg(target_os = "linux")]
    focus_confirm: focus_confirm::FocusConfirm,
    /// The post-summon churn guard deadline: armed by `summon`, judged by
    /// `take_focus_lost`; the `SUMMON_CHURN_GUARD` doc carries the
    /// measured-churn rationale.
    #[cfg(target_os = "linux")]
    churn_guard_until: Option<Instant>,
}

#[cfg(not(target_os = "linux"))]
impl LinuxShell {
    pub fn new() -> Self {
        Self {}
    }
}

/// The stub shell carries no state and `new` reads nothing from the
/// environment, so `Default` just delegates to it; the Linux shell keeps its
/// single environment-reading constructor without a `Default`.
#[cfg(not(target_os = "linux"))]
impl Default for LinuxShell {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(target_os = "linux")]
impl LinuxShell {
    /// Constructs the shell with the Hyprland gate read from the environment.
    /// When the gate is Available the visibility worker starts here, so hide
    /// and summon are ready even before `start`. A non-Hyprland session is not
    /// an error — hide and summon degrade to no-ops, the window stays visible,
    /// and the global keybind reports failure — but the degradation is logged
    /// once, here at startup.
    ///
    /// No `Default`: the only constructor is this one, because it reads the
    /// environment and may log; a `Default` impl would hide that.
    #[allow(clippy::new_without_default)]
    pub fn new() -> Self {
        let hyprland = platform::hyprland_availability();
        if matches!(hyprland, ipc::IpcAvailability::Absent) {
            // The one startup ERROR for the whole degradation: hide, summon
            // and the global keybind all go quiet here.
            tracing::error!(
                "hyprland not detected: HYPRLAND_INSTANCE_SIGNATURE or XDG_RUNTIME_DIR is unset, so window hide, summon and the global keybind are disabled"
            );
        }
        Self::with_hyprland(hyprland, ipc_runtime::IpcLimits::production())
    }

    /// The gate-injecting construction the contract tests use: this dev box
    /// runs a live Hyprland, and a test must never read the environment or
    /// touch the real socket.
    #[cfg(test)]
    fn with_availability(hyprland: ipc::IpcAvailability) -> Self {
        Self::with_hyprland(hyprland, ipc_runtime::IpcLimits::production())
    }

    /// The gate- and limits-injecting construction for tests that exercise
    /// deadline expiry and reply-ceiling overflow at the command-socket seam.
    #[cfg(test)]
    fn with_availability_and_limits(
        hyprland: ipc::IpcAvailability,
        ipc_limits: ipc_runtime::IpcLimits,
    ) -> Self {
        Self::with_hyprland(hyprland, ipc_limits)
    }

    fn with_hyprland(hyprland: ipc::IpcAvailability, ipc_limits: ipc_runtime::IpcLimits) -> Self {
        let visibility_worker = match &hyprland {
            ipc::IpcAvailability::Absent => None,
            ipc::IpcAvailability::Available { socket_path } => {
                match ipc_runtime::VisibilityWorker::start(
                    socket_path.clone(),
                    std::process::id(),
                    ipc_limits,
                ) {
                    Ok(worker) => Some(worker),
                    Err(error) => {
                        tracing::error!("visibility worker could not start: {error}");
                        None
                    }
                }
            }
        };
        Self {
            adapter: None,
            keybind: None,
            wake: None,
            hyprland,
            ipc_limits,
            visibility_worker,
            workspace_watch: None,
            focus_confirm: focus_confirm::FocusConfirm::new(),
            churn_guard_until: None,
        }
    }

    /// Starts the clipboard watcher. The watcher is created on this thread so
    /// a failure (for example, no Wayland socket) reaches the caller; a second
    /// call on a running shell is harmless. The wake signal is kept for the
    /// keybind thread and the workspace watcher, both of which repaint without
    /// waiting for the next frame.
    ///
    /// `_size_budget` is the Size budget the caller hands every adapter start.
    /// The clipboard here retains only the Display text of one copy, so the
    /// budget does not apply and the parameter is ignored; it exists so the
    /// composition root starts both platforms the same way.
    pub fn start(&mut self, wake: WakeSignal, _size_budget: SizeBudget) -> Result<(), ShellError> {
        self.wake = Some(wake.clone());
        self.start_workspace_watch(&wake);
        if self.adapter.is_some() {
            return Ok(());
        }
        self.adapter = Some(platform::ClipboardAdapter::start(wake)?);
        Ok(())
    }

    /// A no-op: nothing in this shell is capped by a size budget, because it
    /// retains only the Display text of one capture and never a Bundle. The
    /// call exists so a settings change reaches both platforms through the
    /// same adapter method; the caller's change applies to the next capture
    /// on the platform that does cap retention.
    pub fn set_size_budget(&self, _size_budget: SizeBudget) {}

    /// Starts the workspace watcher when the gate is Available: it rides this
    /// start and the shutdown, and a failure to spawn it degrades to the
    /// signal never firing — the shell keeps working, and the hide falls
    /// back to whatever frame the compositor gives the window.
    fn start_workspace_watch(&mut self, wake: &WakeSignal) {
        if self.workspace_watch.is_some() {
            return;
        }
        let ipc::IpcAvailability::Available { socket_path } = &self.hyprland else {
            return;
        };
        let event_socket = workspace_watch::event_socket_path(socket_path);
        match workspace_watch::WorkspaceWatcher::start(wake.clone(), event_socket) {
            Ok(watcher) => self.workspace_watch = Some(watcher),
            Err(error) => {
                tracing::error!("workspace watcher could not start: {error}");
            }
        }
    }

    /// Queues the captured content's Display text for the clipboard owner
    /// without blocking. Writes on an unstarted or stopped shell are errors,
    /// never silent no-ops; a queued write reports its result later through
    /// [`Self::try_take_restore_outcome`].
    pub fn write(&self, content: CapturedContent) -> Result<(), ShellError> {
        match &self.adapter {
            Some(adapter) => adapter.write(content),
            None => Err(ShellError::Write(
                "clipboard adapter is not running".to_owned(),
            )),
        }
    }

    /// Takes one capture queued by the clipboard watcher, if any.
    pub fn try_take_capture(&mut self) -> Option<CapturedContent> {
        self.adapter.as_mut()?.try_take_capture()
    }

    /// Takes one clipboard-write outcome reported by the owner, if any.
    pub fn try_take_restore_outcome(&mut self) -> Option<rappel_core::RestoreOutcome> {
        self.adapter.as_mut()?.try_take_restore_outcome()
    }

    /// Starts registering the saved combo without waiting for the
    /// compositor's answer. Returns `None` when the request was accepted and
    /// its eventual `Registered` or `Failed` outcome will arrive through
    /// [`Self::take_keybind_registration`]; returns
    /// `Some(KeybindRegistration::Failed)` only for immediate failures:
    /// outside Hyprland — where the protocol attempt is skipped entirely
    /// without touching any socket or spawning an adapter thread — when the
    /// adapter could not start, or when its command channel is unavailable.
    pub fn start_keybind(&mut self, saved: &Keybind) -> Option<KeybindRegistration> {
        let Some(adapter) = self.keybind_adapter() else {
            return Some(KeybindRegistration::Failed);
        };
        adapter.register(keybind::binding_for(saved))
    }

    /// Applies a rebind by registering the change's new combo without
    /// blocking on the compositor's answer. Returns `None` when the request
    /// was accepted and its eventual outcome will arrive through
    /// [`Self::take_keybind_registration`]; returns
    /// `Some(KeybindRegistration::Failed)` only for immediate failures:
    /// outside Hyprland, when the adapter could not start, or when its
    /// command channel is unavailable.
    pub fn rebind_keybind(&mut self, change: &KeybindChange) -> Option<KeybindRegistration> {
        let Some(adapter) = self.keybind_adapter() else {
            return Some(KeybindRegistration::Failed);
        };
        adapter.register(keybind::binding_for(&change.current))
    }

    /// Takes one press of the active global keybind, if any.
    pub fn try_take_keybind(&self) -> bool {
        self.keybind
            .as_ref()
            .is_some_and(|adapter| adapter.try_take_press())
    }

    /// Takes one workspace-change signal raised by the workspace watcher, if
    /// any. The watcher raises it on every Hyprland workspace-change event;
    /// without a watcher — outside Hyprland, or a failed spawn — the signal
    /// is never raised.
    pub fn try_take_workspace_change(&self) -> bool {
        self.workspace_watch
            .as_ref()
            .is_some_and(workspace_watch::WorkspaceWatcher::try_take_change)
    }

    /// Takes one window-exposure edge raised by the workspace watcher, if
    /// any: the dedicated special workspace became active, so the hidden
    /// window was exposed. The watcher raises it on the Hyprland
    /// `activespecial` events; without a watcher — outside Hyprland, or a
    /// failed spawn — the edge is never raised. An event of the other kind
    /// stays stored for the concealment take, so the two edges drain one
    /// event exactly once.
    pub fn try_take_window_exposed(&self) -> bool {
        self.workspace_watch
            .as_ref()
            .is_some_and(workspace_watch::WorkspaceWatcher::try_take_exposed)
    }

    /// Takes one window-concealment edge raised by the workspace watcher, if
    /// any: the dedicated special workspace ceased to be active, so the
    /// window was concealed. Raised exactly like the exposure edge; an event
    /// of the other kind stays stored for the exposure take.
    pub fn try_take_window_concealed(&self) -> bool {
        self.workspace_watch
            .as_ref()
            .is_some_and(workspace_watch::WorkspaceWatcher::try_take_concealed)
    }

    /// Takes one asynchronous registration outcome — `Registered` or
    /// `Failed` — for a request accepted earlier by [`Self::start_keybind`]
    /// or [`Self::rebind_keybind`]. The frame loop drains these into the
    /// shared registration report.
    pub fn take_keybind_registration(&mut self) -> Option<KeybindRegistration> {
        self.keybind.as_mut()?.take_registration()
    }

    /// The gate match and the adapter the keybind registrations go through:
    /// outside Hyprland there is no adapter and no protocol attempt, so the
    /// caller reports failure. The adapter is spawned on first use.
    fn keybind_adapter(&mut self) -> Option<&mut keybind::KeybindAdapter> {
        if matches!(self.hyprland, ipc::IpcAvailability::Absent) {
            return None;
        }
        if self.keybind.is_none() {
            let wake = self.wake.clone().unwrap_or_else(|| Arc::new(|| {}));
            match keybind::KeybindAdapter::start(wake) {
                Ok(adapter) => self.keybind = Some(adapter),
                Err(error) => {
                    tracing::error!("global keybind adapter could not start: {error}");
                    return None;
                }
            }
        }
        self.keybind.as_mut()
    }

    /// The cursor's monitor. Stub: none, so the UI skips repositioning.
    pub fn cursor_monitor(&self) -> Option<rappel_core::CursorMonitor> {
        None
    }

    /// Moves the window back onto the active workspace, focused, with the
    /// cursor warped to it. The step is submitted to the visibility worker
    /// without waiting for compositor I/O. Outside Hyprland — and on any IPC
    /// failure — this is a no-op: the window stays where it is and the failure
    /// is logged where the step executes. A summon arms the post-summon churn
    /// guard before the gate is checked, so the guard is armed even outside
    /// Hyprland.
    pub fn summon(&mut self) {
        self.churn_guard_until = summon_churn_guard_deadline(Instant::now());
        self.submit_visibility(ipc_runtime::VisibilityStep::Summon);
    }

    /// Hides the window into the dedicated `special:rappel` special workspace:
    /// a silent move while the special workspace is closed; while it is open,
    /// the toggle dispatch that hides the window and returns focus to the
    /// previous workspace — but only for a window that itself sits on the
    /// special workspace, where the user stands on it. A window elsewhere is
    /// left where it is: moving it onto the open special workspace would
    /// expose it. The step is submitted to the visibility worker without
    /// waiting for compositor I/O. Outside Hyprland — and on any IPC failure —
    /// this is a no-op: the window stays visible and the failure is logged
    /// where the step executes.
    pub fn hide(&self) {
        self.submit_visibility(ipc_runtime::VisibilityStep::Hide);
    }

    /// The single gate match shared by hide and summon: no-op when the gate
    /// is Absent or the worker could not start, otherwise replaces the
    /// worker's pending step for this process's window.
    fn submit_visibility(&self, step: ipc_runtime::VisibilityStep) {
        if let Some(worker) = &self.visibility_worker {
            worker.submit(step);
        }
    }

    /// Whether the app's window is the compositor's active window right now —
    /// the ground-truth answer the churn guard's deferred focus-loss edges are
    /// verified against. Outside Hyprland — and on any IPC failure — this is
    /// an `Err` the caller judges: the confirmation fails open and does not
    /// hide. Nothing is logged here: the startup degradation ERROR already
    /// covers the absent gate, and a query failure is a verdict the caller
    /// acts on, not a condition to re-log.
    #[allow(dead_code)]
    pub(crate) fn active_window_is_app(&self) -> Result<bool, ShellError> {
        match &self.hyprland {
            ipc::IpcAvailability::Absent => Err(ShellError::Ipc(
                "hyprland is absent: the active window cannot be queried".to_owned(),
            )),
            ipc::IpcAvailability::Available { socket_path } => {
                ipc_runtime::active_window_is_app(socket_path, std::process::id(), self.ipc_limits)
            }
        }
    }

    /// Judges this frame's focus-loss edge against the post-summon churn guard
    /// and drives the confirmation protocol behind it. The one-shot confirmed
    /// verdict is taken first and outranks everything: it is reported on the
    /// frame that takes it, with or without a fresh edge, inside or after the
    /// guard. A deferred edge is reported false and starts a confirmation only
    /// when none is in flight; further deferred edges coalesce into the running
    /// query. An edge outside the guard passes through unchanged. The confirmed
    /// verdict is raised by a background thread: the compositor query cannot
    /// run on the frame that defers the edge.
    pub fn take_focus_lost(&self, edge: bool) -> bool {
        let confirmed = self.focus_confirm.try_take_confirmed();
        let pending = self.focus_confirm.pending();
        let (focus_lost, action) = judge_focus_edge(
            edge,
            churn_guard_is_active(self.churn_guard_until, Instant::now()),
            pending,
            confirmed,
        );
        if action == FocusEdgeAction::ConfirmFocusLoss {
            self.begin_focus_confirmation();
        }
        focus_lost
    }

    /// Starts the background confirmation of a focus-loss edge deferred by the
    /// post-summon churn guard: the thread waits out the churn, then asks the
    /// compositor whether the window is still the active one. A confirmation
    /// already in flight, or an absent gate, makes the call a no-op — the
    /// deferred edges coalesce into the running query.
    fn begin_focus_confirmation(&self) {
        let ipc::IpcAvailability::Available { socket_path } = &self.hyprland else {
            return;
        };
        // The wake is kept for the keybind thread and the workspace watcher;
        // an unstarted shell falls back to a no-op wake, exactly as the
        // keybind adapter does.
        let wake = self.wake.clone().unwrap_or_else(|| Arc::new(|| {}));
        self.focus_confirm.begin(
            socket_path.clone(),
            std::process::id(),
            wake,
            self.ipc_limits,
        );
    }

    /// Whether a focus-loss confirmation is in flight.
    #[cfg(test)]
    fn focus_confirmation_pending(&self) -> bool {
        self.focus_confirm.pending()
    }

    /// Stops the clipboard, keybind, workspace-watcher and focus-confirmation
    /// threads. Subsequent calls are harmless. The keybind unbinds itself when
    /// its connection drops — the protocol is ephemeral, no unregister call
    /// exists — the watcher stops watching, a running confirmation is
    /// interrupted at its next wait, and the Hyprland IPC connections are per
    /// call, so there is nothing persistent to shut down beyond the threads.
    pub fn shutdown(&mut self) {
        self.adapter.take();
        self.keybind.take();
        self.workspace_watch.take();
        self.focus_confirm.stop();
        if let Some(mut worker) = self.visibility_worker.take() {
            worker.shutdown();
        }
    }
}

#[cfg(target_os = "linux")]
impl Drop for LinuxShell {
    fn drop(&mut self) {
        self.shutdown();
    }
}

#[cfg(all(test, target_os = "linux"))]
mod shell_contract {
    use std::io::Write;
    use std::os::fd::AsRawFd;
    use std::os::unix::net::{UnixListener, UnixStream};
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    use std::sync::{Arc, Condvar, Mutex};
    use std::thread::JoinHandle;
    use std::time::{Duration, Instant};

    use rappel_core::{CapturedContent, Keybind, KeybindChange, KeybindRegistration, SizeBudget};

    use crate::churn_guard::{churn_guard_is_active, summon_churn_guard_deadline};

    use super::{
        LinuxShell, ShellError, WakeSignal, ipc::IpcAvailability, ipc_runtime,
        ipc_runtime::IpcLimits,
    };

    fn noop_wake() -> WakeSignal {
        Arc::new(|| {})
    }

    /// A socket path that can never exist, for the degraded-mode tests.
    fn unreachable_socket_path() -> std::path::PathBuf {
        std::env::temp_dir()
            .join(format!("rappel-ipc-test-{}", std::process::id()))
            .join("hypr")
            .join("signature")
            .join(".socket.sock")
    }

    #[test]
    fn start_is_safe_to_repeat_and_shutdown_is_idempotent() {
        // The absent gate keeps the test hermetic: the workspace watcher only
        // spawns under an Available gate, and a test must never touch the live
        // event socket this dev box happens to run.
        let mut shell = LinuxShell::with_availability(IpcAvailability::Absent);
        // Headless CI has no Wayland socket, so startup may legitimately fail.
        // Neither a repeated start nor a repeated shutdown may panic.
        let started = shell.start(noop_wake(), SizeBudget::default());
        let _ = shell.start(noop_wake(), SizeBudget::default());
        shell.shutdown();
        shell.shutdown();

        if started.is_err() {
            assert!(matches!(
                shell.write(CapturedContent::text("text")),
                Err(ShellError::Write(_))
            ));
        }
    }

    #[test]
    fn write_on_an_unstarted_or_stopped_shell_is_an_error() {
        let shell = LinuxShell::new();
        assert!(matches!(
            shell.write(CapturedContent::text("text")),
            Err(ShellError::Write(_))
        ));

        let mut shell = LinuxShell::with_availability(IpcAvailability::Absent);
        let _ = shell.start(noop_wake(), SizeBudget::default());
        shell.shutdown();
        assert!(matches!(
            shell.write(CapturedContent::text("text")),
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
        // The gate is injected: this dev box runs a live Hyprland, and the
        // absent-gate path must never spawn the keybind thread or touch a
        // socket. The immediate failure is reported by both calls and fires
        // the shared red-mark flow, while the drain stays empty.
        let mut shell = LinuxShell::with_availability(IpcAvailability::Absent);
        assert_eq!(
            shell.start_keybind(&Keybind::default()),
            Some(KeybindRegistration::Failed)
        );
        assert!(shell.keybind.is_none());
        let change = KeybindChange {
            previous: Keybind::default(),
            current: Keybind::default(),
        };
        assert_eq!(
            shell.rebind_keybind(&change),
            Some(KeybindRegistration::Failed)
        );
        assert!(shell.keybind.is_none());
        assert!(!shell.try_take_keybind());
        assert_eq!(shell.take_keybind_registration(), None);
        shell.shutdown();
    }

    #[test]
    fn summon_and_hide_are_safe_no_ops_when_hyprland_is_absent() {
        let mut shell = LinuxShell::with_availability(IpcAvailability::Absent);
        shell.summon();
        shell.hide();
        // The gate does not disturb the adapter side: the shell keeps working.
        assert!(matches!(
            shell.write(CapturedContent::text("text")),
            Err(ShellError::Write(_))
        ));
        shell.shutdown();
    }

    #[test]
    fn a_summon_arms_the_post_summon_churn_guard_before_the_gate() {
        // The arming precedes the gate check: an absent Hyprland still arms
        // the guard, exactly as the composition root did while it owned the
        // deadline.
        let mut shell = LinuxShell::with_availability(IpcAvailability::Absent);
        assert!(!churn_guard_is_active(
            shell.churn_guard_until,
            Instant::now()
        ));

        shell.summon();

        assert!(churn_guard_is_active(
            shell.churn_guard_until,
            Instant::now()
        ));
        shell.shutdown();
    }

    #[test]
    fn the_active_window_query_is_an_error_when_hyprland_is_absent() {
        // The query answers with an error the caller judges — the
        // confirmation fails open — and stays quiet: the startup degradation
        // ERROR already covers the absent gate.
        let mut shell = LinuxShell::with_availability(IpcAvailability::Absent);
        assert!(matches!(
            shell.active_window_is_app(),
            Err(ShellError::Ipc(_))
        ));
        // The gate does not disturb the adapter side: the shell keeps working.
        assert!(matches!(
            shell.write(CapturedContent::text("text")),
            Err(ShellError::Write(_))
        ));
        shell.shutdown();
    }

    #[test]
    fn the_active_window_query_is_an_error_when_the_ipc_socket_is_unreachable() {
        // A path that can never exist: the connect failure is an error the
        // caller judges — no panic, and the shell keeps working.
        let socket_path = unreachable_socket_path();
        let mut shell = LinuxShell::with_availability(IpcAvailability::Available { socket_path });
        assert!(matches!(
            shell.active_window_is_app(),
            Err(ShellError::Ipc(_))
        ));
        assert!(matches!(
            shell.write(CapturedContent::text("text")),
            Err(ShellError::Write(_))
        ));
        shell.shutdown();
    }

    #[test]
    fn take_focus_lost_is_a_safe_no_op_when_hyprland_is_absent() {
        // The absent gate must never spawn a confirmation thread or touch a
        // socket: the slot is never claimed and no verdict is ever raised.
        let mut shell = LinuxShell::with_availability(IpcAvailability::Absent);
        shell.churn_guard_until = summon_churn_guard_deadline(Instant::now());
        assert!(!shell.take_focus_lost(true));
        assert!(!shell.focus_confirmation_pending());
        shell.shutdown();
    }

    #[test]
    fn a_focus_loss_passes_through_unchanged_outside_and_after_the_guard() {
        // The gate says Available but the socket can never exist, so a
        // confirmation would visibly leave the slot claimed. With no guard —
        // and with a guard whose deadline already passed by the adapter's own
        // clock — the edge reaches the state machine unverified and no
        // confirmation starts.
        let socket_path = unreachable_socket_path();
        let mut shell = LinuxShell::with_availability(IpcAvailability::Available { socket_path });

        assert!(shell.take_focus_lost(true));
        assert!(!shell.focus_confirmation_pending());

        shell.churn_guard_until = Some(Instant::now() - Duration::from_millis(1));
        assert!(shell.take_focus_lost(true));
        assert!(!shell.focus_confirmation_pending());

        shell.shutdown();
    }

    #[test]
    fn summon_and_hide_stay_no_ops_when_the_ipc_socket_is_unreachable() {
        // A path that can never exist: the connect failure is the runtime IPC
        // failure the shell must survive — logged where it happens, no panic,
        // and the shell keeps working.
        let socket_path = unreachable_socket_path();
        let mut shell = LinuxShell::with_availability(IpcAvailability::Available { socket_path });
        shell.summon();
        shell.hide();
        assert!(matches!(
            shell.write(CapturedContent::text("text")),
            Err(ShellError::Write(_))
        ));
        shell.shutdown();
    }

    #[test]
    fn the_workspace_watcher_is_a_safe_no_op_when_hyprland_is_absent() {
        // The absent gate must never spawn the watcher or touch a socket:
        // start, a repeated start and the shutdown all stay quiet, and the
        // change signal is never reported.
        let mut shell = LinuxShell::with_availability(IpcAvailability::Absent);
        let _ = shell.start(noop_wake(), SizeBudget::default());
        let _ = shell.start(noop_wake(), SizeBudget::default());
        assert!(!shell.try_take_workspace_change());
        shell.shutdown();
        shell.shutdown();
    }

    #[test]
    fn the_window_edges_are_never_reported_when_hyprland_is_absent() {
        // Without a watcher — the absent gate spawns none — the exposure and
        // concealment edges are never raised, and the takes stay false.
        let mut shell = LinuxShell::with_availability(IpcAvailability::Absent);
        let _ = shell.start(noop_wake(), SizeBudget::default());
        assert!(!shell.try_take_window_exposed());
        assert!(!shell.try_take_window_concealed());
        shell.shutdown();
    }

    #[test]
    fn an_unreachable_event_socket_keeps_retrying_quietly_until_shutdown() {
        // The gate says Available but the socket can never exist: the watcher
        // must stay alive and quiet on its reconnect backoff, raise no signal,
        // never spin or panic, and shut down cleanly and promptly.
        let socket_path = unreachable_socket_path();
        let mut shell = LinuxShell::with_availability(IpcAvailability::Available { socket_path });
        let _ = shell.start(noop_wake(), SizeBudget::default());
        // Give the watcher time to fail its immediate connect and enter the
        // backoff: it must remain alive and silent throughout.
        std::thread::sleep(Duration::from_millis(350));
        assert!(!shell.try_take_workspace_change());
        assert!(!shell.try_take_window_exposed());
        assert!(!shell.try_take_window_concealed());
        let started = Instant::now();
        shell.shutdown();
        assert!(
            started.elapsed() < Duration::from_secs(1),
            "shutdown must not wait out a reconnect backoff"
        );
        shell.shutdown();
    }

    #[test]
    fn a_workspace_change_event_raises_the_change_signal_from_the_event_socket() {
        // A stand-in event socket on a temp path — never the live Hyprland
        // socket: a `workspace` line arriving on it must raise the pending
        // change signal the frame loop takes, with the safety-net wakes on
        // top of it. The signal is absent until the line arrives, and once
        // raised it is taken exactly once.
        let dir = std::env::temp_dir().join(format!("rappel-watch-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("temp dir");
        let event_socket = dir.join(".socket2.sock");
        let _ = std::fs::remove_file(&event_socket);
        let listener = UnixListener::bind(&event_socket).expect("bind event socket");
        listener
            .set_nonblocking(true)
            .expect("nonblocking listener");

        let wakes = Arc::new(AtomicUsize::new(0));
        let counted = Arc::clone(&wakes);
        let wake: WakeSignal = Arc::new(move || {
            counted.fetch_add(1, Ordering::SeqCst);
        });
        let mut shell = LinuxShell::with_availability(IpcAvailability::Available {
            socket_path: dir.join(".socket.sock"),
        });
        let _ = shell.start(wake, SizeBudget::default());

        // The signal is absent until a classified line arrives.
        assert!(!shell.try_take_workspace_change());

        // Accept the watcher's connection within a deadline, then broadcast a
        // workspace change.
        let deadline = Instant::now() + Duration::from_secs(5);
        let mut stream = loop {
            match listener.accept() {
                Ok((stream, _)) => break stream,
                Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                    assert!(
                        Instant::now() < deadline,
                        "the watcher never connected to the event socket"
                    );
                    std::thread::sleep(Duration::from_millis(10));
                }
                Err(error) => panic!("accept failed: {error}"),
            }
        };
        stream
            .write_all(b"workspace>>3\n")
            .expect("write the event line");

        // The raise stores the signal before it wakes, so polling the take
        // both waits for the raise and asserts the one-shot contract.
        let mut raised = false;
        while Instant::now() < deadline {
            if shell.try_take_workspace_change() {
                raised = true;
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(raised, "the workspace change never raised the signal");
        // Taken exactly once: the second take reports nothing.
        assert!(!shell.try_take_workspace_change());

        // The safety-net wakes fire too; the first one lands with the raise.
        let wake_deadline = Instant::now() + Duration::from_millis(500);
        while wakes.load(Ordering::SeqCst) == 0 {
            assert!(
                Instant::now() < wake_deadline,
                "the raise never woke the frame loop"
            );
            std::thread::sleep(Duration::from_millis(10));
        }
        shell.shutdown();
        let _ = std::fs::remove_file(&event_socket);
        let _ = std::fs::remove_dir_all(&dir);
    }

    const FAKE_ACCEPT_TIMEOUT: Duration = Duration::from_secs(2);

    fn accept_within(listener: &UnixListener, timeout: Duration) -> Option<UnixStream> {
        let deadline = Instant::now() + timeout;
        loop {
            match listener.accept() {
                Ok((stream, _)) => return Some(stream),
                Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                    if Instant::now() >= deadline {
                        return None;
                    }
                    std::thread::sleep(Duration::from_millis(5));
                }
                Err(_) => return None,
            }
        }
    }

    fn read_request(stream: &mut UnixStream) -> String {
        let mut request = [0u8; 256];
        let read = std::io::Read::read(stream, &mut request).unwrap_or(0);
        String::from_utf8_lossy(&request[..read]).into_owned()
    }

    /// Waits until at least `expected_count` requests have been recorded, then
    /// returns the recorded requests. Visibility steps execute on a worker
    /// thread, so sequence assertions wait against a deadline rather than
    /// reading immediately after the public call.
    fn wait_for_requests(recorded: &Arc<Mutex<Vec<String>>>, expected_count: usize) -> Vec<String> {
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            let requests = recorded.lock().expect("the recorder lock").clone();
            if requests.len() >= expected_count {
                return requests;
            }
            assert!(
                Instant::now() < deadline,
                "timed out waiting for {expected_count} requests; recorded {requests:?}"
            );
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    fn stand_in_command_socket(
        test: &str,
    ) -> (std::path::PathBuf, UnixListener, Arc<Mutex<Vec<String>>>) {
        let dir =
            std::env::temp_dir().join(format!("rappel-confirm-{test}-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("temp dir");
        let path = dir.join(".socket.sock");
        let _ = std::fs::remove_file(&path);
        let listener = UnixListener::bind(&path).expect("bind the stand-in command socket");
        listener
            .set_nonblocking(true)
            .expect("nonblocking stand-in listener");
        (path, listener, Arc::new(Mutex::new(Vec::new())))
    }

    /// A stand-in command socket with canned replies: it accepts one
    /// connection per reply, reads the request, writes the reply and closes —
    /// the Hyprland one-request-per-connection protocol. It is never the live
    /// socket: the gate is injected with this path, and a test must never
    /// touch the real compositor.
    fn fake_command_socket(
        test: &str,
        replies: Vec<String>,
    ) -> (std::path::PathBuf, std::thread::JoinHandle<()>) {
        let (path, server, _recorded) = fake_command_socket_recording(test, replies);
        (path, server)
    }

    /// The same stand-in, plus the recorder: every request wire string the
    /// stand-in reads is pushed to the shared vector before its reply goes
    /// out, so a test can pin the exact command sequence the shell
    /// dispatched. Visibility steps run on a background worker, so tests
    /// await the expected request count before asserting; the assertion runs
    /// before the join, so a failing behaviour reports instead of waiting on a
    /// server that never receives another connection.
    fn fake_command_socket_recording(
        test: &str,
        replies: Vec<String>,
    ) -> (
        std::path::PathBuf,
        std::thread::JoinHandle<()>,
        Arc<Mutex<Vec<String>>>,
    ) {
        fake_command_socket_bytes_recording_within(
            test,
            replies.into_iter().map(String::into_bytes).collect(),
            FAKE_ACCEPT_TIMEOUT,
        )
    }

    fn fake_command_socket_bytes(
        test: &str,
        replies: Vec<Vec<u8>>,
    ) -> (std::path::PathBuf, std::thread::JoinHandle<()>) {
        let (path, server, _recorded) =
            fake_command_socket_bytes_recording_within(test, replies, FAKE_ACCEPT_TIMEOUT);
        (path, server)
    }

    fn fake_command_socket_bytes_recording(
        test: &str,
        replies: Vec<Vec<u8>>,
    ) -> (
        std::path::PathBuf,
        std::thread::JoinHandle<()>,
        Arc<Mutex<Vec<String>>>,
    ) {
        fake_command_socket_bytes_recording_within(test, replies, FAKE_ACCEPT_TIMEOUT)
    }

    fn fake_command_socket_bytes_recording_within(
        test: &str,
        replies: Vec<Vec<u8>>,
        accept_timeout: Duration,
    ) -> (
        std::path::PathBuf,
        std::thread::JoinHandle<()>,
        Arc<Mutex<Vec<String>>>,
    ) {
        let (path, listener, recorded) = stand_in_command_socket(test);
        let thread_recorded = Arc::clone(&recorded);
        let server = std::thread::spawn(move || {
            for reply in replies {
                let Some(mut stream) = accept_within(&listener, accept_timeout) else {
                    break;
                };
                thread_recorded
                    .lock()
                    .expect("the recorder lock")
                    .push(read_request(&mut stream));
                let _ = stream.write_all(&reply);
                // Dropping the stream closes the connection: the client's
                // read-to-end finishes.
            }
        });
        (path, server, recorded)
    }

    /// A stand-in that reads the first request and holds its connection open
    /// without replying, then answers each later connection with the given
    /// replies in order.
    fn stalled_then_replied_command_socket(
        test: &str,
        later_replies: Vec<Vec<u8>>,
    ) -> (
        std::path::PathBuf,
        std::thread::JoinHandle<()>,
        Arc<Mutex<Vec<String>>>,
    ) {
        let (path, listener, recorded) = stand_in_command_socket(test);
        let thread_recorded = Arc::clone(&recorded);
        let server = std::thread::spawn(move || {
            let Some(mut stalled) = accept_within(&listener, FAKE_ACCEPT_TIMEOUT) else {
                return;
            };
            thread_recorded
                .lock()
                .expect("the recorder lock")
                .push(read_request(&mut stalled));
            for reply in later_replies {
                let Some(mut stream) = accept_within(&listener, FAKE_ACCEPT_TIMEOUT) else {
                    break;
                };
                thread_recorded
                    .lock()
                    .expect("the recorder lock")
                    .push(read_request(&mut stream));
                let _ = stream.write_all(&reply);
            }
            drop(stalled);
        });
        (path, server, recorded)
    }

    /// The socket path under the stand-in's temp dir, for cleanup.
    fn stand_in_dir(path: &std::path::Path) -> std::path::PathBuf {
        path.parent().expect("stand-in dir").to_path_buf()
    }

    struct Gate {
        state: Mutex<GateState>,
        changed: Condvar,
    }

    struct GateState {
        arrived: bool,
        released: bool,
    }

    impl Gate {
        fn new() -> Arc<Self> {
            Arc::new(Self {
                state: Mutex::new(GateState {
                    arrived: false,
                    released: false,
                }),
                changed: Condvar::new(),
            })
        }

        fn arrive_and_wait(&self) {
            let mut state = self.state.lock().expect("the gate lock");
            state.arrived = true;
            self.changed.notify_all();
            while !state.released {
                state = self
                    .changed
                    .wait(state)
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
            }
        }

        fn wait_until_arrived(&self, timeout: Duration) {
            let deadline = Instant::now() + timeout;
            let mut state = self.state.lock().expect("the gate lock");
            while !state.arrived {
                let now = Instant::now();
                assert!(
                    now < deadline,
                    "the worker never reached the handshake gate"
                );
                let (next, _) = self
                    .changed
                    .wait_timeout(state, deadline - now)
                    .expect("the gate lock");
                state = next;
            }
        }

        fn release(&self) {
            let mut state = self.state.lock().expect("the gate lock");
            state.released = true;
            self.changed.notify_all();
        }
    }

    struct ScriptedExchange {
        reply: Vec<u8>,
        gate: Option<Arc<Gate>>,
    }

    impl ScriptedExchange {
        fn reply(reply: Vec<u8>) -> Self {
            Self { reply, gate: None }
        }

        fn gated(reply: Vec<u8>, gate: Arc<Gate>) -> Self {
            Self {
                reply,
                gate: Some(gate),
            }
        }
    }

    /// A handshaken stand-in command socket for visibility-worker tests: each
    /// scripted exchange accepts one connection, records its request, waits at
    /// an optional gate and writes its reply. After the script it keeps
    /// accepting and recording any extra connections until stopped, so an
    /// unexpected duplicate or stale queued execution shows up in the
    /// recorded requests.
    struct ControlledCommandSocket {
        path: std::path::PathBuf,
        recorded: Arc<Mutex<Vec<String>>>,
        gates: Vec<Arc<Gate>>,
        stop_flag: Arc<AtomicBool>,
        server: Option<JoinHandle<()>>,
    }

    impl ControlledCommandSocket {
        fn start(test: &str, exchanges: Vec<ScriptedExchange>) -> Self {
            let (path, listener, recorded) = stand_in_command_socket(test);
            let thread_recorded = Arc::clone(&recorded);
            let stop_flag = Arc::new(AtomicBool::new(false));
            let thread_stop = Arc::clone(&stop_flag);
            let gates = exchanges
                .iter()
                .filter_map(|exchange| exchange.gate.clone())
                .collect::<Vec<_>>();
            let server = std::thread::spawn(move || {
                for exchange in exchanges {
                    let Some(mut stream) = accept_within(&listener, FAKE_ACCEPT_TIMEOUT) else {
                        break;
                    };
                    thread_recorded
                        .lock()
                        .expect("the recorder lock")
                        .push(read_request(&mut stream));
                    if let Some(gate) = exchange.gate {
                        gate.arrive_and_wait();
                    }
                    let _ = stream.write_all(&exchange.reply);
                }
                while !thread_stop.load(Ordering::SeqCst) {
                    if let Some(mut stream) = accept_within(&listener, Duration::from_millis(20)) {
                        thread_recorded
                            .lock()
                            .expect("the recorder lock")
                            .push(read_request(&mut stream));
                    }
                }
            });
            Self {
                path,
                recorded,
                gates,
                stop_flag,
                server: Some(server),
            }
        }

        fn path(&self) -> &std::path::Path {
            &self.path
        }

        fn recorded(&self) -> Arc<Mutex<Vec<String>>> {
            Arc::clone(&self.recorded)
        }

        fn stop(&mut self) {
            for gate in &self.gates {
                gate.release();
            }
            self.stop_flag.store(true, Ordering::SeqCst);
            if let Some(server) = self.server.take() {
                let _ = server.join();
            }
        }
    }

    impl Drop for ControlledCommandSocket {
        fn drop(&mut self) {
            self.stop();
            let _ = std::fs::remove_dir_all(stand_in_dir(&self.path));
        }
    }

    /// A `j/clients` reply carrying exactly one client window at `pid` on the
    /// workspace object `workspace` — the reply contract the hide judges the
    /// window's own workspace with.
    fn clients_reply_with(pid: u32, workspace: &str) -> String {
        format!(r#"[{{"id":5,"pid":{pid},"workspace":{workspace}}}]"#)
    }

    /// The companion to [`clients_reply_with`]: the same single-client reply
    /// in the field order the compositor emits — the workspace object before
    /// the `pid`, a trailing key after it. The hide verdict cannot depend on
    /// the field order of the reply.
    fn clients_reply_with_workspace_before_pid(pid: u32, workspace: &str) -> String {
        format!(r#"[{{"workspace":{workspace},"pid":{pid},"xwayland":false,"stableId":"0x0"}}]"#)
    }

    #[test]
    fn a_confirmed_focus_loss_raises_the_one_shot_verdict_from_the_command_socket() {
        // The stand-in answers with a pid that is not this process's: the
        // window is not the active window, so the deferred edge was a genuine
        // loss. The verdict is raised exactly once, the seam reports it, and
        // the safety-net wakes fire with it.
        let stranger_pid = std::process::id() + 1;
        let (path, server) = fake_command_socket(
            "genuine",
            vec![format!(r#"{{"address":"0x1","pid":{stranger_pid}}}"#)],
        );
        let wakes = Arc::new(AtomicUsize::new(0));
        let counted = Arc::clone(&wakes);
        let wake: WakeSignal = Arc::new(move || {
            counted.fetch_add(1, Ordering::SeqCst);
        });
        let mut shell = LinuxShell::with_availability(IpcAvailability::Available {
            socket_path: path.clone(),
        });
        let _ = shell.start(wake, SizeBudget::default());
        shell.churn_guard_until = summon_churn_guard_deadline(Instant::now());

        // The deferred edge starts the confirmation and is not reported.
        assert!(
            !shell.take_focus_lost(true),
            "a deferred edge must not be reported"
        );
        assert!(
            shell.focus_confirmation_pending(),
            "the deferred edge must claim the confirmation slot"
        );

        // The verdict is raised before the slot clears, so polling the seam
        // both waits for the verdict and asserts the one-shot contract.
        let deadline = Instant::now() + Duration::from_secs(5);
        let mut raised = false;
        while Instant::now() < deadline {
            if shell.take_focus_lost(false) {
                raised = true;
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(raised, "the confirmed loss never raised the verdict");
        // Taken exactly once: the next frame reports nothing.
        assert!(
            !shell.take_focus_lost(false),
            "the verdict must be one-shot"
        );

        // The safety-net wakes fire too; the first one lands with the verdict.
        let wake_deadline = Instant::now() + Duration::from_millis(500);
        while wakes.load(Ordering::SeqCst) == 0 {
            assert!(
                Instant::now() < wake_deadline,
                "the verdict never woke the frame loop"
            );
            std::thread::sleep(Duration::from_millis(10));
        }

        // The slot clears behind the verdict.
        let clear_deadline = Instant::now() + Duration::from_secs(1);
        while shell.focus_confirmation_pending() {
            assert!(
                Instant::now() < clear_deadline,
                "the pending slot never cleared"
            );
            std::thread::sleep(Duration::from_millis(10));
        }

        shell.shutdown();
        let _ = server.join();
        let _ = std::fs::remove_dir_all(stand_in_dir(&path));
    }

    #[test]
    fn a_churned_focus_loss_raises_no_verdict_and_clears_the_slot_for_a_later_edge() {
        // First reply: the window IS the active window (this process's pid) —
        // the deferred edge was the summon's own churn, and the verdict is
        // silence. Second reply: a pid that is not ours — the restart leg
        // proves a later genuine edge still confirms once the slot is clear.
        let own_pid = std::process::id();
        let (path, server) = fake_command_socket(
            "churn",
            vec![
                format!(r#"{{"address":"0x1","pid":{own_pid}}}"#),
                format!(r#"{{"address":"0x2","pid":{}}}"#, own_pid + 1),
            ],
        );
        let mut shell = LinuxShell::with_availability(IpcAvailability::Available {
            socket_path: path.clone(),
        });
        shell.churn_guard_until = summon_churn_guard_deadline(Instant::now());

        assert!(
            !shell.take_focus_lost(true),
            "the deferred edge must not be reported"
        );
        assert!(shell.focus_confirmation_pending());
        // While the confirmation runs, further deferred frames report nothing.
        let deadline = Instant::now() + Duration::from_secs(5);
        while shell.focus_confirmation_pending() {
            assert!(!shell.take_focus_lost(false), "churn must raise no verdict");
            assert!(
                Instant::now() < deadline,
                "the churn confirmation never finished"
            );
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(!shell.take_focus_lost(false), "churn must raise no verdict");

        // A later edge can still be confirmed: the slot was cleared, so the
        // next deferred edge starts a confirmation — and this time the
        // genuine verdict lands.
        shell.churn_guard_until = summon_churn_guard_deadline(Instant::now());
        assert!(
            !shell.take_focus_lost(true),
            "the second deferred edge must not be reported"
        );
        assert!(
            shell.focus_confirmation_pending(),
            "a cleared slot must allow a new confirmation"
        );
        let deadline = Instant::now() + Duration::from_secs(5);
        let mut raised = false;
        while Instant::now() < deadline {
            if shell.take_focus_lost(false) {
                raised = true;
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(
            raised,
            "the restarted confirmation never raised the verdict"
        );

        shell.shutdown();
        let _ = server.join();
        let _ = std::fs::remove_dir_all(stand_in_dir(&path));
    }

    #[test]
    fn a_failed_focus_loss_query_fails_open_and_clears_the_slot_for_a_later_edge() {
        // First reply: a rejection — the query cannot answer, so the verdict
        // fails open (no hide, no verdict) and the slot clears. Second reply:
        // a pid that is not ours — the restart leg proves the failure left a
        // later genuine edge still confirmable.
        let stranger_pid = std::process::id() + 1;
        let (path, server) = fake_command_socket(
            "query-error",
            vec![
                "unknown request".to_owned(),
                format!(r#"{{"address":"0x2","pid":{stranger_pid}}}"#),
            ],
        );
        let mut shell = LinuxShell::with_availability(IpcAvailability::Available {
            socket_path: path.clone(),
        });
        shell.churn_guard_until = summon_churn_guard_deadline(Instant::now());

        assert!(
            !shell.take_focus_lost(true),
            "the deferred edge must not be reported"
        );
        assert!(shell.focus_confirmation_pending());
        let deadline = Instant::now() + Duration::from_secs(5);
        while shell.focus_confirmation_pending() {
            assert!(
                !shell.take_focus_lost(false),
                "a failed query must fail open without a verdict"
            );
            assert!(
                Instant::now() < deadline,
                "the failed confirmation never finished"
            );
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(
            !shell.take_focus_lost(false),
            "a failed query must fail open without a verdict"
        );

        shell.churn_guard_until = summon_churn_guard_deadline(Instant::now());
        assert!(
            !shell.take_focus_lost(true),
            "the second deferred edge must not be reported"
        );
        assert!(
            shell.focus_confirmation_pending(),
            "a cleared slot must allow a new confirmation"
        );
        let deadline = Instant::now() + Duration::from_secs(5);
        let mut raised = false;
        while Instant::now() < deadline {
            if shell.take_focus_lost(false) {
                raised = true;
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(
            raised,
            "the restarted confirmation never raised the verdict"
        );

        shell.shutdown();
        let _ = server.join();
        let _ = std::fs::remove_dir_all(stand_in_dir(&path));
    }

    #[test]
    fn a_hide_while_the_special_workspace_is_open_and_the_window_sits_on_it_dispatches_the_toggle_and_not_the_move()
     {
        // A move while standing on the special workspace is a compositor
        // no-op; the toggle dispatch is the one that hides there and returns
        // focus to the previous workspace — but only for a window that itself
        // sits on the special workspace. The stand-in answers the monitors
        // query with the open shape and the clients query with this process's
        // window on the special workspace: the recorded sequence must be the
        // two queries, then the toggle — never the move.
        let open_monitors =
            r#"[{"id":1,"name":"eDP-1","specialWorkspace":{"id":-96,"name":"special:rappel"}}]"#;
        let on_special =
            clients_reply_with(std::process::id(), r#"{"id":-96,"name":"special:rappel"}"#);
        let (path, server, recorded) = fake_command_socket_recording(
            "hide-open",
            vec![open_monitors.to_owned(), on_special, "ok".to_owned()],
        );
        let shell = LinuxShell::with_availability(IpcAvailability::Available {
            socket_path: path.clone(),
        });

        shell.hide();

        let requests = wait_for_requests(&recorded, 3);
        assert_eq!(
            requests,
            vec![
                "j/monitors".to_owned(),
                "j/clients".to_owned(),
                r#"dispatch hl.dsp.workspace.toggle_special("rappel")"#.to_owned(),
            ],
            "an open special workspace with the window on it must dispatch the toggle, never the move"
        );
        let _ = server.join();
        let _ = std::fs::remove_dir_all(stand_in_dir(&path));
    }

    #[test]
    fn a_hide_judges_the_clients_reply_in_the_emitted_field_order_exactly_as_in_any_other_order() {
        // The clients reply carries the field order the compositor emits —
        // the workspace object before the pid, a trailing key after it — and
        // the hide verdict cannot depend on it. First hide: the window sits
        // on the special workspace, so the toggle dispatches. Second: the
        // window sits elsewhere, so nothing dispatches. Both verdicts come
        // from the emitted-order shape, end to end through the platform seam.
        let open_monitors =
            r#"[{"id":1,"name":"eDP-1","specialWorkspace":{"id":-96,"name":"special:rappel"}}]"#;
        let on_special = clients_reply_with_workspace_before_pid(
            std::process::id(),
            r#"{"id":-96,"name":"special:rappel"}"#,
        );
        let elsewhere =
            clients_reply_with_workspace_before_pid(std::process::id(), r#"{"id":2,"name":"2"}"#);
        let (path, server, recorded) = fake_command_socket_recording(
            "hide-emitted-order",
            vec![
                open_monitors.to_owned(),
                on_special,
                "ok".to_owned(),
                open_monitors.to_owned(),
                elsewhere,
            ],
        );
        let shell = LinuxShell::with_availability(IpcAvailability::Available {
            socket_path: path.clone(),
        });

        shell.hide();
        let _ = wait_for_requests(&recorded, 3);
        shell.hide();

        let requests = wait_for_requests(&recorded, 5);
        assert_eq!(
            requests,
            vec![
                "j/monitors".to_owned(),
                "j/clients".to_owned(),
                r#"dispatch hl.dsp.workspace.toggle_special("rappel")"#.to_owned(),
                "j/monitors".to_owned(),
                "j/clients".to_owned(),
            ],
            "the emitted field order must judge the window's workspace exactly as any other order"
        );
        let _ = server.join();
        let _ = std::fs::remove_dir_all(stand_in_dir(&path));
    }

    #[test]
    fn a_hide_while_the_special_workspace_is_open_and_the_window_sits_elsewhere_dispatches_nothing()
    {
        // The window is already out of the user's view: moving it onto the
        // open special workspace would expose it to the user standing there,
        // and the toggle would act on the focused monitor blind. The recorded
        // sequence is the two queries and nothing else — no move, no toggle.
        let open_monitors =
            r#"[{"id":1,"name":"eDP-1","specialWorkspace":{"id":-96,"name":"special:rappel"}}]"#;
        let elsewhere = clients_reply_with(std::process::id(), r#"{"id":2,"name":"2"}"#);
        let (path, server, recorded) = fake_command_socket_recording(
            "hide-elsewhere",
            vec![open_monitors.to_owned(), elsewhere],
        );
        let shell = LinuxShell::with_availability(IpcAvailability::Available {
            socket_path: path.clone(),
        });

        shell.hide();

        let requests = wait_for_requests(&recorded, 2);
        assert_eq!(
            requests,
            vec!["j/monitors".to_owned(), "j/clients".to_owned()],
            "a window elsewhere while the special workspace is open must dispatch nothing"
        );
        let _ = server.join();
        let _ = std::fs::remove_dir_all(stand_in_dir(&path));
    }

    #[test]
    fn a_hide_when_the_clients_reply_cannot_place_the_window_dispatches_nothing() {
        // First hide: the clients reply is malformed — the matched client's
        // workspace cannot be judged. Second: it carries no client for this
        // process's pid. Both fail safe to no dispatch at all: never a move
        // onto an open special workspace, never a blind toggle.
        let open_monitors =
            r#"[{"id":1,"name":"eDP-1","specialWorkspace":{"id":-96,"name":"special:rappel"}}]"#;
        let malformed = format!(
            r#"[{{"id":5,"pid":{},"workspace":{{"id":-96}}"#,
            std::process::id()
        );
        let stranger = clients_reply_with(
            std::process::id() + 1,
            r#"{"id":-96,"name":"special:rappel"}"#,
        );
        let (path, server, recorded) = fake_command_socket_recording(
            "hide-unplaceable",
            vec![
                open_monitors.to_owned(),
                malformed,
                open_monitors.to_owned(),
                stranger,
            ],
        );
        let shell = LinuxShell::with_availability(IpcAvailability::Available {
            socket_path: path.clone(),
        });

        shell.hide();
        let _ = wait_for_requests(&recorded, 2);
        shell.hide();

        let requests = wait_for_requests(&recorded, 4);
        assert_eq!(
            requests,
            vec![
                "j/monitors".to_owned(),
                "j/clients".to_owned(),
                "j/monitors".to_owned(),
                "j/clients".to_owned(),
            ],
            "a clients reply that cannot place the window must dispatch nothing"
        );
        let _ = server.join();
        let _ = std::fs::remove_dir_all(stand_in_dir(&path));
    }

    #[test]
    fn a_hide_while_the_special_workspace_is_closed_dispatches_the_move_exactly_as_before() {
        // The closed shape falls through to the plain move — the wire string
        // byte-identical to the pinned hide command — after the monitors
        // query, exactly as the hide behaved before the query existed.
        let closed_monitors = r#"[{"id":1,"name":"eDP-1","specialWorkspace":{"id":0,"name":""}}]"#;
        let (path, server, recorded) = fake_command_socket_recording(
            "hide-closed",
            vec![closed_monitors.to_owned(), "ok".to_owned()],
        );
        let shell = LinuxShell::with_availability(IpcAvailability::Available {
            socket_path: path.clone(),
        });

        shell.hide();

        let requests = wait_for_requests(&recorded, 2);
        let move_command = format!(
            r#"dispatch hl.dsp.window.move({{ workspace = "special:rappel", follow = false, window = "pid:{}" }})"#,
            std::process::id()
        );
        assert_eq!(requests, vec!["j/monitors".to_owned(), move_command]);
        let _ = server.join();
        let _ = std::fs::remove_dir_all(stand_in_dir(&path));
    }

    #[test]
    fn a_malformed_or_missing_monitors_reply_fails_safe_to_the_move() {
        // The monitors query answers neither a usable reply — an empty,
        // missing reply and a garbage reply — and the hide must fail safe to
        // the plain move, exactly as before: the query is the one new leg,
        // and it must never become a new failure mode.
        let (path, server, recorded) = fake_command_socket_recording(
            "hide-failsafe",
            vec![
                String::new(),
                "ok".to_owned(),
                "not json".to_owned(),
                "ok".to_owned(),
            ],
        );
        let shell = LinuxShell::with_availability(IpcAvailability::Available {
            socket_path: path.clone(),
        });

        shell.hide();
        let _ = wait_for_requests(&recorded, 2);
        shell.hide();

        let requests = wait_for_requests(&recorded, 4);
        let move_command = format!(
            r#"dispatch hl.dsp.window.move({{ workspace = "special:rappel", follow = false, window = "pid:{}" }})"#,
            std::process::id()
        );
        assert_eq!(
            requests,
            vec![
                "j/monitors".to_owned(),
                move_command.clone(),
                "j/monitors".to_owned(),
                move_command,
            ],
            "an unjudgable monitors reply must fail safe to the plain move"
        );
        let _ = server.join();
        let _ = std::fs::remove_dir_all(stand_in_dir(&path));
    }

    fn short_limits(max_reply_bytes: usize) -> IpcLimits {
        IpcLimits::for_tests(Duration::from_millis(120), max_reply_bytes)
    }

    #[test]
    fn a_stalled_active_window_query_times_out_promptly_and_a_later_query_still_works() {
        let stranger_pid = std::process::id() + 1;
        let later_reply = format!(r#"{{"pid":{stranger_pid}}}"#).into_bytes();
        let (path, server, recorded) =
            stalled_then_replied_command_socket("active-timeout", vec![later_reply]);
        let mut shell = LinuxShell::with_availability_and_limits(
            IpcAvailability::Available {
                socket_path: path.clone(),
            },
            short_limits(1024),
        );

        let started = Instant::now();
        let error = shell
            .active_window_is_app()
            .expect_err("the stalled query must time out");
        assert!(
            matches!(error, ShellError::Ipc(ref message) if message.contains("timed out")),
            "the timeout must be a bounded Ipc error: {error:?}"
        );
        assert!(
            started.elapsed() < Duration::from_secs(1),
            "the stalled query must return promptly"
        );

        assert_eq!(
            shell.active_window_is_app(),
            Ok(false),
            "a later query must still work"
        );
        assert_eq!(
            recorded.lock().expect("the recorder lock").clone(),
            vec!["j/activewindow".to_owned(), "j/activewindow".to_owned()]
        );
        shell.shutdown();
        let _ = server.join();
        let _ = std::fs::remove_dir_all(stand_in_dir(&path));
    }

    #[test]
    fn a_full_listener_backlog_times_out_the_connect_leg_bounded() {
        let dir = std::env::temp_dir().join(format!(
            "rappel-confirm-backlog-timeout-{}",
            std::process::id()
        ));
        std::fs::create_dir_all(&dir).expect("temp dir");
        let path = dir.join(".socket.sock");
        let _ = std::fs::remove_file(&path);
        let listener = UnixListener::bind(&path).expect("bind the stand-in command socket");
        let listening = unsafe { libc::listen(listener.as_raw_fd(), 0) };
        assert_eq!(
            listening, 0,
            "shrink the stand-in backlog to one connection"
        );
        let occupied = UnixStream::connect(&path).expect("fill the stand-in backlog");

        let mut shell = LinuxShell::with_availability_and_limits(
            IpcAvailability::Available {
                socket_path: path.clone(),
            },
            short_limits(1024),
        );
        let started = Instant::now();
        let error = shell
            .active_window_is_app()
            .expect_err("a full listener backlog must time out the connect leg");
        assert!(
            matches!(error, ShellError::Ipc(ref message) if message.contains("timed out")),
            "a full listener backlog must be a bounded connect timeout: {error:?}"
        );
        assert!(
            started.elapsed() < Duration::from_secs(1),
            "a full listener backlog must not hang the caller"
        );
        shell.shutdown();
        drop(occupied);
        drop(listener);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_stalled_hide_times_out_without_sending_the_move_and_a_later_hide_still_works() {
        let closed_monitors = r#"[{"id":1,"name":"eDP-1","specialWorkspace":{"id":0,"name":""}}]"#;
        let (path, server, recorded) = stalled_then_replied_command_socket(
            "hide-timeout",
            vec![closed_monitors.as_bytes().to_vec(), b"ok".to_vec()],
        );
        let mut shell = LinuxShell::with_availability_and_limits(
            IpcAvailability::Available {
                socket_path: path.clone(),
            },
            short_limits(1024),
        );
        let move_command = format!(
            r#"dispatch hl.dsp.window.move({{ workspace = "special:rappel", follow = false, window = "pid:{}" }})"#,
            std::process::id()
        );

        let started = Instant::now();
        shell.hide();
        assert!(
            started.elapsed() < Duration::from_secs(1),
            "submitting the stalled hide must return promptly"
        );
        assert_eq!(
            wait_for_requests(&recorded, 1),
            vec!["j/monitors".to_owned()],
            "the stalled hide must start its monitors query"
        );
        std::thread::sleep(Duration::from_millis(250));
        assert_eq!(
            recorded.lock().expect("the recorder lock").clone(),
            vec!["j/monitors".to_owned()],
            "an expired operation must not start the move leg"
        );

        shell.hide();
        assert_eq!(
            wait_for_requests(&recorded, 3),
            vec![
                "j/monitors".to_owned(),
                "j/monitors".to_owned(),
                move_command,
            ],
            "a later hide with a fresh operation budget must still work"
        );
        shell.shutdown();
        let _ = server.join();
        let _ = std::fs::remove_dir_all(stand_in_dir(&path));
    }

    #[test]
    fn a_stalled_summon_times_out_without_a_move_and_a_later_summon_still_works() {
        let workspace_reply = r#"{"id":5,"name":"5","monitor":"eDP-1"}"#;
        let (path, server, recorded) = stalled_then_replied_command_socket(
            "summon-timeout",
            vec![workspace_reply.as_bytes().to_vec(), b"ok".to_vec()],
        );
        let mut shell = LinuxShell::with_availability_and_limits(
            IpcAvailability::Available {
                socket_path: path.clone(),
            },
            short_limits(1024),
        );
        let move_command = format!(
            r#"dispatch hl.dsp.window.move({{ workspace = 5, window = "pid:{}" }})"#,
            std::process::id()
        );

        let started = Instant::now();
        shell.summon();
        assert!(
            started.elapsed() < Duration::from_secs(1),
            "submitting the stalled summon must return promptly"
        );
        assert_eq!(
            wait_for_requests(&recorded, 1),
            vec!["j/activeworkspace".to_owned()],
            "the stalled summon must start its active workspace query"
        );
        std::thread::sleep(Duration::from_millis(250));
        assert_eq!(
            recorded.lock().expect("the recorder lock").clone(),
            vec!["j/activeworkspace".to_owned()],
            "an expired summon must not start the move leg"
        );

        shell.summon();
        assert_eq!(
            wait_for_requests(&recorded, 3),
            vec![
                "j/activeworkspace".to_owned(),
                "j/activeworkspace".to_owned(),
                move_command,
            ],
            "a later summon with a fresh operation budget must still work"
        );
        shell.shutdown();
        let _ = server.join();
        let _ = std::fs::remove_dir_all(stand_in_dir(&path));
    }

    #[test]
    fn an_over_ceiling_monitors_reply_fails_safe_to_the_plain_move() {
        let open_monitors =
            r#"[{"id":1,"name":"eDP-1","specialWorkspace":{"id":-96,"name":"special:rappel"}}]"#;
        let (path, server, recorded) = fake_command_socket_bytes_recording(
            "monitors-over-ceiling",
            vec![open_monitors.as_bytes().to_vec(), b"ok".to_vec()],
        );
        let shell = LinuxShell::with_availability_and_limits(
            IpcAvailability::Available {
                socket_path: path.clone(),
            },
            IpcLimits::for_tests(Duration::from_secs(2), 32),
        );

        shell.hide();

        let move_command = format!(
            r#"dispatch hl.dsp.window.move({{ workspace = "special:rappel", follow = false, window = "pid:{}" }})"#,
            std::process::id()
        );
        assert_eq!(
            wait_for_requests(&recorded, 2),
            vec!["j/monitors".to_owned(), move_command],
            "an over-ceiling monitors reply must fail safe to the plain move"
        );
        let _ = server.join();
        let _ = std::fs::remove_dir_all(stand_in_dir(&path));
    }

    #[test]
    fn an_over_ceiling_workspace_reply_fails_summon_without_a_move() {
        let workspace_reply = r#"{"id":5,"name":"5","monitor":"eDP-1"}"#;
        let (path, server, recorded) = fake_command_socket_bytes_recording_within(
            "workspace-over-ceiling",
            vec![workspace_reply.as_bytes().to_vec(), b"ok".to_vec()],
            Duration::from_millis(200),
        );
        let mut shell = LinuxShell::with_availability_and_limits(
            IpcAvailability::Available {
                socket_path: path.clone(),
            },
            IpcLimits::for_tests(Duration::from_secs(2), 32),
        );

        shell.summon();

        assert_eq!(
            wait_for_requests(&recorded, 1),
            vec!["j/activeworkspace".to_owned()],
            "an over-ceiling workspace reply must fail the summon without a move"
        );
        shell.shutdown();
        let _ = server.join();
        let _ = std::fs::remove_dir_all(stand_in_dir(&path));
    }

    #[test]
    fn an_over_ceiling_active_window_reply_fails_open_quietly_and_clears_the_slot() {
        let stranger_pid = std::process::id() + 1;
        let (path, server, recorded) = fake_command_socket_bytes_recording(
            "active-over-ceiling",
            vec![
                vec![b'x'; 64],
                format!(r#"{{"pid":{stranger_pid}}}"#).into_bytes(),
            ],
        );
        let wakes = Arc::new(AtomicUsize::new(0));
        let counted = Arc::clone(&wakes);
        let wake: WakeSignal = Arc::new(move || {
            counted.fetch_add(1, Ordering::SeqCst);
        });
        let mut shell = LinuxShell::with_availability_and_limits(
            IpcAvailability::Available {
                socket_path: path.clone(),
            },
            IpcLimits::for_tests(Duration::from_secs(1), 32),
        );
        let _ = shell.start(wake, SizeBudget::default());
        shell.churn_guard_until = summon_churn_guard_deadline(Instant::now());

        assert!(!shell.take_focus_lost(true));
        assert!(shell.focus_confirmation_pending());
        let deadline = Instant::now() + Duration::from_secs(5);
        while shell.focus_confirmation_pending() {
            assert!(
                !shell.take_focus_lost(false),
                "an over-ceiling query must fail open without a verdict"
            );
            assert!(
                Instant::now() < deadline,
                "the over-ceiling confirmation never finished"
            );
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(
            !shell.take_focus_lost(false),
            "an over-ceiling query must fail open without a verdict"
        );
        assert_eq!(
            wakes.load(Ordering::SeqCst),
            0,
            "an over-ceiling query must stay quiet"
        );
        assert_eq!(
            recorded.lock().expect("the recorder lock").clone(),
            vec!["j/activewindow".to_owned()]
        );

        shell.churn_guard_until = summon_churn_guard_deadline(Instant::now());
        assert!(!shell.take_focus_lost(true));
        assert!(shell.focus_confirmation_pending());
        let deadline = Instant::now() + Duration::from_secs(5);
        let mut raised = false;
        while Instant::now() < deadline {
            if shell.take_focus_lost(false) {
                raised = true;
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(
            raised,
            "a later genuine edge must still confirm after an over-ceiling reply"
        );
        assert_eq!(
            recorded.lock().expect("the recorder lock").clone(),
            vec!["j/activewindow".to_owned(), "j/activewindow".to_owned()]
        );
        shell.shutdown();
        let _ = server.join();
        let _ = std::fs::remove_dir_all(stand_in_dir(&path));
    }

    #[test]
    fn a_timed_out_focus_confirmation_fails_open_and_a_later_edge_still_confirms() {
        let stranger_pid = std::process::id() + 1;
        let second_reply = format!(r#"{{"pid":{stranger_pid}}}"#).into_bytes();
        let (path, server, recorded) =
            stalled_then_replied_command_socket("focus-timeout", vec![second_reply]);
        let wakes = Arc::new(AtomicUsize::new(0));
        let counted = Arc::clone(&wakes);
        let wake: WakeSignal = Arc::new(move || {
            counted.fetch_add(1, Ordering::SeqCst);
        });
        let mut shell = LinuxShell::with_availability_and_limits(
            IpcAvailability::Available {
                socket_path: path.clone(),
            },
            short_limits(1024),
        );
        let _ = shell.start(wake, SizeBudget::default());
        shell.churn_guard_until = summon_churn_guard_deadline(Instant::now());

        assert!(!shell.take_focus_lost(true));
        assert!(shell.focus_confirmation_pending());
        let deadline = Instant::now() + Duration::from_secs(5);
        while shell.focus_confirmation_pending() {
            assert!(
                !shell.take_focus_lost(false),
                "a timed out query must raise no verdict"
            );
            assert!(
                Instant::now() < deadline,
                "the timed out confirmation never cleared its slot"
            );
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(
            !shell.take_focus_lost(false),
            "a timed out query must raise no verdict"
        );
        assert_eq!(
            wakes.load(Ordering::SeqCst),
            0,
            "a timed out query must stay quiet"
        );
        assert_eq!(
            recorded.lock().expect("the recorder lock").clone(),
            vec!["j/activewindow".to_owned()]
        );

        shell.churn_guard_until = summon_churn_guard_deadline(Instant::now());
        assert!(!shell.take_focus_lost(true));
        assert!(shell.focus_confirmation_pending());
        let deadline = Instant::now() + Duration::from_secs(5);
        let mut raised = false;
        while Instant::now() < deadline {
            if shell.take_focus_lost(false) {
                raised = true;
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(
            raised,
            "a later genuine edge must still confirm after a timeout"
        );
        assert_eq!(
            recorded.lock().expect("the recorder lock").clone(),
            vec!["j/activewindow".to_owned(), "j/activewindow".to_owned()]
        );
        shell.shutdown();
        let _ = server.join();
        let _ = std::fs::remove_dir_all(stand_in_dir(&path));
    }

    #[test]
    fn invalid_utf8_replies_keep_the_read_error_and_the_existing_fail_safes() {
        let (active_path, active_server) =
            fake_command_socket_bytes("invalid-utf8-active", vec![vec![0xff, 0xfe]]);
        let mut shell = LinuxShell::with_availability(IpcAvailability::Available {
            socket_path: active_path.clone(),
        });
        let error = shell
            .active_window_is_app()
            .expect_err("invalid UTF-8 must be a read error");
        assert_eq!(
            error,
            ShellError::Ipc("read failed: stream did not contain valid UTF-8".to_owned())
        );
        shell.shutdown();
        let _ = active_server.join();
        let _ = std::fs::remove_dir_all(stand_in_dir(&active_path));

        let (hide_path, hide_server, recorded) = fake_command_socket_bytes_recording(
            "invalid-utf8-hide",
            vec![vec![0xff, 0xfe], b"ok".to_vec()],
        );
        let shell = LinuxShell::with_availability(IpcAvailability::Available {
            socket_path: hide_path.clone(),
        });
        shell.hide();
        let move_command = format!(
            r#"dispatch hl.dsp.window.move({{ workspace = "special:rappel", follow = false, window = "pid:{}" }})"#,
            std::process::id()
        );
        assert_eq!(
            wait_for_requests(&recorded, 2),
            vec!["j/monitors".to_owned(), move_command],
            "an invalid UTF-8 monitors reply must fail safe to the plain move"
        );
        let _ = hide_server.join();
        let _ = std::fs::remove_dir_all(stand_in_dir(&hide_path));

        let (summon_path, summon_server, recorded) =
            fake_command_socket_bytes_recording("invalid-utf8-summon", vec![vec![0xff, 0xfe]]);
        let mut shell = LinuxShell::with_availability(IpcAvailability::Available {
            socket_path: summon_path.clone(),
        });
        shell.summon();
        assert_eq!(
            wait_for_requests(&recorded, 1),
            vec!["j/activeworkspace".to_owned()],
            "an invalid UTF-8 workspace reply must fail the summon without a move"
        );
        shell.shutdown();
        let _ = summon_server.join();
        let _ = std::fs::remove_dir_all(stand_in_dir(&summon_path));
    }

    #[test]
    fn an_overlong_or_nul_socket_path_is_a_bounded_error_without_panicking() {
        use std::os::unix::ffi::OsStringExt;

        let overlong = std::path::PathBuf::from(format!("/tmp/{}", "a".repeat(200)));
        let with_nul = std::path::PathBuf::from(std::ffi::OsString::from_vec(
            b"/tmp/rappel\0socket".to_vec(),
        ));
        for socket_path in [overlong, with_nul] {
            let mut shell =
                LinuxShell::with_availability(IpcAvailability::Available { socket_path });
            assert!(matches!(
                shell.active_window_is_app(),
                Err(ShellError::Ipc(_))
            ));
            shell.hide();
            shell.summon();
            shell.shutdown();
        }
    }

    #[test]
    fn a_rejected_toggle_dispatch_is_reported_like_a_rejected_move() {
        // The public hide logs the failure; the error pattern itself is
        // pinned here at the runtime seam: a rejection of the toggle
        // dispatch — and, mirrored, of the plain move — is the same
        // `ShellError::Ipc` carrying the raw reply, judged exactly as a
        // failed move was judged before. The toggle leg answers the clients
        // query with the window on the special workspace, so the toggle is
        // the dispatch that gets rejected.
        let open_monitors =
            r#"[{"id":1,"name":"eDP-1","specialWorkspace":{"id":-96,"name":"special:rappel"}}]"#;
        let closed_monitors = r#"[{"id":1,"name":"eDP-1","specialWorkspace":{"id":0,"name":""}}]"#;
        let on_special =
            clients_reply_with(std::process::id(), r#"{"id":-96,"name":"special:rappel"}"#);

        let (toggle_path, toggle_server) = fake_command_socket(
            "hide-toggle-rejected",
            vec![
                open_monitors.to_owned(),
                on_special,
                "unknown request".to_owned(),
            ],
        );
        let toggle_error =
            ipc_runtime::hide(&toggle_path, std::process::id(), IpcLimits::production())
                .expect_err("the rejected toggle dispatch must be an error");

        let (move_path, move_server) = fake_command_socket(
            "hide-move-rejected",
            vec![closed_monitors.to_owned(), "unknown request".to_owned()],
        );
        let move_error = ipc_runtime::hide(&move_path, std::process::id(), IpcLimits::production())
            .expect_err("the rejected move must be an error");

        for error in [toggle_error, move_error] {
            assert!(
                matches!(error, ShellError::Ipc(ref message) if message.contains("unknown request")),
                "the rejection must be an Ipc error carrying the raw reply: {error:?}"
            );
        }
        let _ = toggle_server.join();
        let _ = move_server.join();
        let _ = std::fs::remove_dir_all(stand_in_dir(&toggle_path));
        let _ = std::fs::remove_dir_all(stand_in_dir(&move_path));
    }

    #[test]
    fn hide_returns_immediately_while_the_command_socket_never_replies() {
        let gate = Gate::new();
        let server = ControlledCommandSocket::start(
            "visibility-hide-immediate",
            vec![ScriptedExchange::gated(Vec::new(), Arc::clone(&gate))],
        );
        let recorded = server.recorded();
        let mut shell = LinuxShell::with_availability(IpcAvailability::Available {
            socket_path: server.path().to_path_buf(),
        });

        let started = Instant::now();
        shell.hide();
        let elapsed = started.elapsed();
        assert!(
            elapsed < Duration::from_millis(500),
            "hide must return immediately instead of waiting for a reply: {elapsed:?}"
        );
        gate.wait_until_arrived(Duration::from_secs(2));
        assert_eq!(
            wait_for_requests(&recorded, 1),
            vec!["j/monitors".to_owned()],
            "the worker must send the hide query off the caller thread"
        );

        shell.shutdown();
        drop(server);
    }

    #[test]
    fn summon_returns_immediately_while_the_command_socket_never_replies() {
        let gate = Gate::new();
        let server = ControlledCommandSocket::start(
            "visibility-summon-immediate",
            vec![ScriptedExchange::gated(Vec::new(), Arc::clone(&gate))],
        );
        let recorded = server.recorded();
        let mut shell = LinuxShell::with_availability(IpcAvailability::Available {
            socket_path: server.path().to_path_buf(),
        });

        let started = Instant::now();
        shell.summon();
        let elapsed = started.elapsed();
        assert!(
            elapsed < Duration::from_millis(500),
            "summon must return immediately instead of waiting for a reply: {elapsed:?}"
        );
        gate.wait_until_arrived(Duration::from_secs(2));
        assert_eq!(
            wait_for_requests(&recorded, 1),
            vec!["j/activeworkspace".to_owned()],
            "the worker must send the summon query off the caller thread"
        );

        shell.shutdown();
        drop(server);
    }

    #[test]
    fn hide_and_summon_are_quiet_no_ops_when_the_visibility_worker_is_absent() {
        let (path, server, recorded) =
            fake_command_socket_recording("visibility-worker-absent", Vec::new());
        let mut shell = LinuxShell::with_availability(IpcAvailability::Available {
            socket_path: path.clone(),
        });
        shell.visibility_worker = None;

        shell.hide();
        shell.summon();

        assert!(
            recorded.lock().expect("the recorder lock").is_empty(),
            "a missing visibility worker must not send commands"
        );
        shell.shutdown();
        let _ = server.join();
        let _ = std::fs::remove_dir_all(stand_in_dir(&path));
    }

    #[test]
    fn a_newer_pending_step_replaces_the_pending_step_and_duplicates_collapse() {
        let closed_monitors = r#"[{"id":1,"name":"eDP-1","specialWorkspace":{"id":0,"name":""}}]"#;
        let workspace_reply = r#"{"id":5,"name":"5","monitor":"eDP-1"}"#;
        let gate = Gate::new();
        let server = ControlledCommandSocket::start(
            "visibility-pending-collapse",
            vec![
                ScriptedExchange::gated(closed_monitors.as_bytes().to_vec(), Arc::clone(&gate)),
                ScriptedExchange::reply(b"ok".to_vec()),
                ScriptedExchange::reply(workspace_reply.as_bytes().to_vec()),
                ScriptedExchange::reply(b"ok".to_vec()),
            ],
        );
        let recorded = server.recorded();
        let mut shell = LinuxShell::with_availability(IpcAvailability::Available {
            socket_path: server.path().to_path_buf(),
        });
        let hide_move = format!(
            r#"dispatch hl.dsp.window.move({{ workspace = "special:rappel", follow = false, window = "pid:{}" }})"#,
            std::process::id()
        );
        let summon_move = format!(
            r#"dispatch hl.dsp.window.move({{ workspace = 5, window = "pid:{}" }})"#,
            std::process::id()
        );

        shell.hide();
        gate.wait_until_arrived(Duration::from_secs(2));
        shell.hide();
        shell.summon();
        shell.summon();
        gate.release();

        let requests = wait_for_requests(&recorded, 4);
        assert_eq!(
            requests,
            vec![
                "j/monitors".to_owned(),
                hide_move,
                "j/activeworkspace".to_owned(),
                summon_move,
            ],
            "the in-flight hide must finish, then only the latest pending summon must run"
        );
        std::thread::sleep(Duration::from_millis(200));
        assert_eq!(
            recorded.lock().expect("the recorder lock").len(),
            4,
            "replaced and duplicate pending steps must not execute"
        );
        shell.shutdown();
        drop(server);
    }

    #[test]
    fn shutdown_during_a_stalled_request_returns_promptly() {
        let gate = Gate::new();
        let server = ControlledCommandSocket::start(
            "visibility-shutdown-stalled",
            vec![ScriptedExchange::gated(Vec::new(), Arc::clone(&gate))],
        );
        let recorded = server.recorded();
        let mut shell = LinuxShell::with_availability(IpcAvailability::Available {
            socket_path: server.path().to_path_buf(),
        });

        shell.hide();
        gate.wait_until_arrived(Duration::from_secs(2));
        assert_eq!(
            wait_for_requests(&recorded, 1),
            vec!["j/monitors".to_owned()],
            "the hide must be stalled in its first query"
        );

        let started = Instant::now();
        shell.shutdown();
        let elapsed = started.elapsed();
        assert!(
            elapsed < Duration::from_millis(400),
            "shutdown must interrupt the stalled request promptly: {elapsed:?}"
        );
        drop(server);
        assert_eq!(
            recorded.lock().expect("the recorder lock").clone(),
            vec!["j/monitors".to_owned()],
            "an aborted stalled hide must not send its move leg"
        );
    }

    #[test]
    fn dropping_the_shell_during_a_stalled_request_stops_the_worker_promptly() {
        let gate = Gate::new();
        let server = ControlledCommandSocket::start(
            "visibility-drop-stalled",
            vec![ScriptedExchange::gated(Vec::new(), Arc::clone(&gate))],
        );
        let recorded = server.recorded();
        let shell = LinuxShell::with_availability(IpcAvailability::Available {
            socket_path: server.path().to_path_buf(),
        });

        shell.hide();
        gate.wait_until_arrived(Duration::from_secs(2));
        assert_eq!(
            wait_for_requests(&recorded, 1),
            vec!["j/monitors".to_owned()],
            "the hide must be stalled in its first query"
        );

        let started = Instant::now();
        drop(shell);
        let elapsed = started.elapsed();
        assert!(
            elapsed < Duration::from_millis(400),
            "dropping the shell must interrupt the stalled request promptly: {elapsed:?}"
        );
        drop(server);
        assert_eq!(
            recorded.lock().expect("the recorder lock").clone(),
            vec!["j/monitors".to_owned()],
            "a dropped shell must not send the stalled hide's move leg"
        );
    }

    #[test]
    fn shutdown_discards_a_pending_visibility_step() {
        let closed_monitors = r#"[{"id":1,"name":"eDP-1","specialWorkspace":{"id":0,"name":""}}]"#;
        let gate = Gate::new();
        let server = ControlledCommandSocket::start(
            "visibility-shutdown-pending",
            vec![ScriptedExchange::gated(
                closed_monitors.as_bytes().to_vec(),
                Arc::clone(&gate),
            )],
        );
        let recorded = server.recorded();
        let mut shell = LinuxShell::with_availability(IpcAvailability::Available {
            socket_path: server.path().to_path_buf(),
        });

        shell.hide();
        gate.wait_until_arrived(Duration::from_secs(2));
        assert_eq!(
            wait_for_requests(&recorded, 1),
            vec!["j/monitors".to_owned()],
            "the hide must be stalled in its first query"
        );
        shell.summon();

        let started = Instant::now();
        shell.shutdown();
        let elapsed = started.elapsed();
        assert!(
            elapsed < Duration::from_millis(400),
            "shutdown must discard the pending step without waiting out the deadline: {elapsed:?}"
        );
        gate.release();
        std::thread::sleep(Duration::from_millis(200));
        assert_eq!(
            recorded.lock().expect("the recorder lock").clone(),
            vec!["j/monitors".to_owned()],
            "the pending summon and the aborted hide must not execute"
        );
        drop(server);
    }

    #[test]
    fn normal_shutdown_is_silent_and_repeated_shutdown_is_harmless() {
        let closed_monitors = r#"[{"id":1,"name":"eDP-1","specialWorkspace":{"id":0,"name":""}}]"#;
        let server = ControlledCommandSocket::start(
            "visibility-shutdown-normal",
            vec![
                ScriptedExchange::reply(closed_monitors.as_bytes().to_vec()),
                ScriptedExchange::reply(b"ok".to_vec()),
            ],
        );
        let recorded = server.recorded();
        let mut shell = LinuxShell::with_availability(IpcAvailability::Available {
            socket_path: server.path().to_path_buf(),
        });
        let hide_move = format!(
            r#"dispatch hl.dsp.window.move({{ workspace = "special:rappel", follow = false, window = "pid:{}" }})"#,
            std::process::id()
        );

        shell.hide();
        assert_eq!(
            wait_for_requests(&recorded, 2),
            vec!["j/monitors".to_owned(), hide_move],
            "the hide must complete before shutdown"
        );

        let started = Instant::now();
        shell.shutdown();
        assert!(
            started.elapsed() < Duration::from_millis(400),
            "an idle worker must shut down promptly"
        );
        shell.shutdown();
        std::thread::sleep(Duration::from_millis(100));
        assert_eq!(
            recorded.lock().expect("the recorder lock").len(),
            2,
            "shutdown must not issue any further commands"
        );
        drop(server);
    }

    #[test]
    fn hide_and_summon_after_shutdown_are_quiet_no_ops() {
        let server = ControlledCommandSocket::start("visibility-post-shutdown", Vec::new());
        let recorded = server.recorded();
        let mut shell = LinuxShell::with_availability(IpcAvailability::Available {
            socket_path: server.path().to_path_buf(),
        });

        shell.shutdown();
        shell.hide();
        shell.summon();
        shell.hide();
        shell.summon();
        shell.shutdown();
        std::thread::sleep(Duration::from_millis(150));
        assert!(
            recorded.lock().expect("the recorder lock").is_empty(),
            "hide and summon after shutdown must not send commands"
        );
        drop(server);
    }

    #[test]
    fn an_in_flight_hide_finishes_before_a_newer_summon_starts() {
        let closed_monitors = r#"[{"id":1,"name":"eDP-1","specialWorkspace":{"id":0,"name":""}}]"#;
        let workspace_reply = r#"{"id":5,"name":"5","monitor":"eDP-1"}"#;
        let gate = Gate::new();
        let server = ControlledCommandSocket::start(
            "visibility-in-flight-atomic",
            vec![
                ScriptedExchange::gated(closed_monitors.as_bytes().to_vec(), Arc::clone(&gate)),
                ScriptedExchange::reply(b"ok".to_vec()),
                ScriptedExchange::reply(workspace_reply.as_bytes().to_vec()),
                ScriptedExchange::reply(b"ok".to_vec()),
            ],
        );
        let recorded = server.recorded();
        let mut shell = LinuxShell::with_availability(IpcAvailability::Available {
            socket_path: server.path().to_path_buf(),
        });
        let hide_move = format!(
            r#"dispatch hl.dsp.window.move({{ workspace = "special:rappel", follow = false, window = "pid:{}" }})"#,
            std::process::id()
        );
        let summon_move = format!(
            r#"dispatch hl.dsp.window.move({{ workspace = 5, window = "pid:{}" }})"#,
            std::process::id()
        );

        shell.hide();
        gate.wait_until_arrived(Duration::from_secs(2));
        shell.summon();
        gate.release();

        let requests = wait_for_requests(&recorded, 4);
        assert_eq!(
            requests,
            vec![
                "j/monitors".to_owned(),
                hide_move,
                "j/activeworkspace".to_owned(),
                summon_move,
            ],
            "the in-flight hide must record its move leg before the newer summon starts"
        );
        std::thread::sleep(Duration::from_millis(200));
        assert_eq!(
            recorded.lock().expect("the recorder lock").len(),
            4,
            "no extra visibility step may run after the newer step completes"
        );
        shell.shutdown();
        drop(server);
    }
}
