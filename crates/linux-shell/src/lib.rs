//! Adapter boundary for the Linux clipboard and global-keybind integration.
//!
//! Policy stays in `rappel-core`. The clipboard watcher, its echo guard, the
//! shell translations and the keybind adapter live here; OS-specific code is
//! gated behind `target_os = "linux"` so the pure seams also build on other
//! hosts.

use std::fmt;
use std::sync::Arc;

#[cfg(target_os = "linux")]
use std::path::Path;

#[cfg(any(target_os = "linux", test))]
mod echo;

#[cfg(any(target_os = "linux", test))]
mod ipc;

#[cfg(target_os = "linux")]
mod keybind;

#[cfg(target_os = "linux")]
mod platform;

#[cfg(any(target_os = "linux", test))]
mod translate;

#[cfg(target_os = "linux")]
mod vicinae;

#[cfg(target_os = "linux")]
mod workspace_watch;

#[cfg(target_os = "linux")]
use rappel_core::{Keybind, KeybindChange, KeybindRegistration};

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
    /// The workspace watcher, spawned on `start` when the gate is Available:
    /// it raises the pending workspace-change signal on the Hyprland
    /// workspace events, because the workspace-switch path never delivers
    /// the focus-loss edge a shown window's hide rides on every other path.
    #[cfg(target_os = "linux")]
    workspace_watch: Option<workspace_watch::WorkspaceWatcher>,
}

#[cfg(not(target_os = "linux"))]
impl LinuxShell {
    pub fn new() -> Self {
        Self {}
    }
}

#[cfg(target_os = "linux")]
impl LinuxShell {
    /// Constructs the shell with the Hyprland gate read from the environment.
    /// A non-Hyprland session is not an error — hide and summon degrade to
    /// no-ops, the window stays visible, and the global keybind reports
    /// failure — but the degradation is logged once, here at startup.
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
        Self {
            adapter: None,
            keybind: None,
            wake: None,
            hyprland,
            workspace_watch: None,
        }
    }

    /// The gate-injecting construction the contract tests use: this dev box
    /// runs a live Hyprland, and a test must never read the environment or
    /// touch the real socket.
    #[cfg(test)]
    fn with_availability(hyprland: ipc::IpcAvailability) -> Self {
        Self {
            adapter: None,
            keybind: None,
            wake: None,
            hyprland,
            workspace_watch: None,
        }
    }

    /// Starts the clipboard watcher. The watcher is created on this thread so
    /// a failure (for example, no Wayland socket) reaches the caller; a second
    /// call on a running shell is harmless. The wake signal is kept for the
    /// keybind thread and the workspace watcher, both of which repaint without
    /// waiting for the next frame.
    pub fn start(&mut self, wake: WakeSignal) -> Result<(), ShellError> {
        self.wake = Some(wake.clone());
        self.start_workspace_watch(&wake);
        if self.adapter.is_some() {
            return Ok(());
        }
        self.adapter = Some(platform::ClipboardAdapter::start(wake)?);
        Ok(())
    }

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

    /// Registers the saved combo and waits for the compositor's first
    /// answer. Outside Hyprland the protocol attempt is skipped entirely:
    /// the registration fails — the shared settings flow marks the required
    /// field — without touching any socket.
    pub fn start_keybind(&mut self, saved: &Keybind) -> KeybindRegistration {
        let Some(adapter) = self.keybind_adapter() else {
            return KeybindRegistration::Failed;
        };
        adapter.register(keybind::binding_for(saved))
    }

    /// Applies a rebind by destroying the active binding and registering the
    /// change's new combo, blocking on the compositor's answer.
    pub fn rebind_keybind(&mut self, change: &KeybindChange) -> KeybindRegistration {
        let Some(adapter) = self.keybind_adapter() else {
            return KeybindRegistration::Failed;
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

    /// Takes one registration result that landed without a UI call waiting
    /// for it: the denial of the one-shot re-request after a runtime
    /// revocation. The frame loop feeds these into the shared registration
    /// report, exactly like a synchronous failure.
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
    /// cursor warped to it. Outside Hyprland — and on any IPC failure — this
    /// is a no-op: the window stays where it is and the failure is logged
    /// where it happens.
    pub fn summon(&self) {
        self.with_hyprland_ipc(platform::hyprland_summon, "summon");
    }

    /// Moves the window silently into the dedicated `special:rappel` special
    /// workspace. Outside Hyprland — and on any IPC failure — this is a
    /// no-op: the window stays visible and the failure is logged where it
    /// happens.
    pub fn hide(&self) {
        self.with_hyprland_ipc(platform::hyprland_hide, "hide");
    }

    /// The single gate match shared by hide and summon: a no-op when the
    /// gate is Absent, otherwise runs the platform call for this process's
    /// window and logs the failure where it happens.
    fn with_hyprland_ipc(
        &self,
        run: impl FnOnce(&Path, u32) -> Result<(), ShellError>,
        what: &str,
    ) {
        match &self.hyprland {
            ipc::IpcAvailability::Absent => {}
            ipc::IpcAvailability::Available { socket_path } => {
                if let Err(error) = run(socket_path, std::process::id()) {
                    tracing::error!("window {what} failed: {error}");
                }
            }
        }
    }

    /// Stops the clipboard, keybind and workspace-watcher threads. Subsequent
    /// calls are harmless. The keybind unbinds itself when its connection
    /// drops — the protocol is ephemeral, no unregister call exists — the
    /// watcher stops watching, and the Hyprland IPC connections are per call,
    /// so there is nothing persistent to shut down beyond the threads.
    pub fn shutdown(&mut self) {
        self.adapter.take();
        self.keybind.take();
        self.workspace_watch.take();
    }
}

#[cfg(all(test, target_os = "linux"))]
mod shell_contract {
    use std::io::Write;
    use std::os::unix::net::UnixListener;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::time::{Duration, Instant};

    use rappel_core::{Keybind, KeybindChange, KeybindRegistration};

    use super::{LinuxShell, ShellError, WakeSignal, ipc::IpcAvailability};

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

        let mut shell = LinuxShell::with_availability(IpcAvailability::Absent);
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
        // The gate is injected: this dev box runs a live Hyprland, and the
        // absent-gate path must never spawn the keybind thread or touch a
        // socket. The failure is what fires the shared red-mark flow.
        let mut shell = LinuxShell::with_availability(IpcAvailability::Absent);
        assert_eq!(
            shell.start_keybind(&Keybind::default()),
            KeybindRegistration::Failed
        );
        let change = KeybindChange {
            previous: Keybind::default(),
            current: Keybind::default(),
        };
        assert_eq!(shell.rebind_keybind(&change), KeybindRegistration::Failed);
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
            shell.write("text".into()),
            Err(ShellError::Write(_))
        ));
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
            shell.write("text".into()),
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
        let _ = shell.start(noop_wake());
        let _ = shell.start(noop_wake());
        assert!(!shell.try_take_workspace_change());
        shell.shutdown();
        shell.shutdown();
    }

    #[test]
    fn an_unreachable_event_socket_degrades_to_a_quiet_stop() {
        // The gate says Available but the socket can never exist: the watcher
        // must log its one failure, exit, and never spin or panic; the
        // shutdown joins it cleanly, and the change signal stays absent.
        let socket_path = unreachable_socket_path();
        let mut shell = LinuxShell::with_availability(IpcAvailability::Available { socket_path });
        let _ = shell.start(noop_wake());
        assert!(!shell.try_take_workspace_change());
        shell.shutdown();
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
        let _ = shell.start(wake);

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
}
