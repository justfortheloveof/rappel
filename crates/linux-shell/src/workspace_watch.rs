//! The workspace watcher: the Hyprland event-socket subscription that raises
//! the pending workspace-change signal when the active workspace changes.
//!
//! Why it exists: the workspace-switch path never delivers the focus-loss
//! edge a shown window's hide rides on every other path — the compositor
//! notifies nothing there, so the hide can never be driven by the focus
//! edge. The event socket is the one channel that stays alive while the
//! window is idle: the watcher reads it on its own thread and raises the
//! one-shot signal the frame loop takes the same way it takes a keybind
//! press, so the switch itself runs the logic pass that hides the window.
//!
//! The signal is the fix's actuation; the wakes are a safety net only. An
//! explicit wake can be swallowed by egui's repaint guard — no public
//! mechanism resets that guard — so a hide may wait for the next frame the
//! window gets. The pending signal survives until a pass consumes it, so the
//! judgement stays correct whenever a pass runs.
//!
//! The wake schedule (~0 ms, +0.5 s, +1.5 s) runs on a short-lived thread
//! spawned per raise, so the reader never blocks on it and keeps consuming
//! the broadcast — the live switch's twin `workspacev2` line would
//! otherwise land ~1.5 s late and re-raise the signal long after the
//! switch. A twin line arriving while the signal is still pending
//! coalesces into the raise already scheduled: only an absent→present
//! transition raises and starts a schedule.
//!
//! The socket is the broadcast event socket (`.socket2.sock`), not the
//! command socket the IPC client uses; connecting to it has no effect on the
//! compositor beyond receiving its broadcasts. A pure classification function
//! judges each line, and the thread is a safe no-op whenever the socket is
//! unreachable.

use std::io::{BufRead, BufReader, ErrorKind};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use crate::WakeSignal;
use crate::platform;

/// The read-timeout slice: the blocking read times out regularly so a
/// shutdown is noticed within one slice; a timeout simply means no event
/// arrived, never a failure.
const READ_POLL: Duration = Duration::from_millis(250);

/// The wake retries run after a raise, on the waker thread spawned for it,
/// so the wakes land at ~0 ms, ~0.5 s and ~1.5 s after the event line. They
/// are a safety net for the case where no deadline cycle is armed: egui's
/// repaint guard swallows cross-thread wakes while `repaint_delay` is latched
/// at zero, and a retry lands once a pass has reset that latch. Each retry is
/// a cheap no-op once a pass has already taken the signal.
const WAKE_RETRIES: [Duration; 2] = [Duration::from_millis(500), Duration::from_secs(1)];

/// The event-socket path: the broadcast socket sits beside the command socket
/// the IPC client uses, under the same instance directory.
pub(crate) fn event_socket_path(command_socket: &Path) -> PathBuf {
    command_socket.with_file_name(".socket2.sock")
}

/// Whether an event-socket line announces a workspace change worth a signal.
///
/// The qualification is deliberately minimal: the live switch broadcast the
/// `workspace` and `workspacev2` events together, and those two names are the
/// only ones that announce the active workspace changing — the change that
/// leaves a shown window sitting on an inactive workspace, with no
/// focus-loss edge ever arriving for its hide. Focus, layout and window-move
/// events fire far more often and never change the active workspace: the
/// shell's own hide and summon moves broadcast `movewindow`, and moving a
/// window onto or away from the active workspace leaves the active workspace
/// alone, so neither qualifies.
pub(crate) fn is_workspace_change(line: &str) -> bool {
    let Some((event, _)) = line.split_once(">>") else {
        return false;
    };
    matches!(event, "workspace" | "workspacev2")
}

/// Consumes the stored workspace-change flag, if any: the watcher thread
/// stores the flag on a classified event line and this reports whether a
/// change was waiting, clearing it so each change reaches the app exactly
/// once. The flag survives until a pass takes it, so a raise whose wakes are
/// all swallowed still lands on the next pass the switch arms.
pub(crate) fn take_change(changed: &AtomicBool) -> bool {
    changed.swap(false, Ordering::AcqRel)
}

/// Stores the pending signal for a classified line, reporting whether this
/// raise transitioned the signal from absent to present. Only a transition
/// raises: the live switch broadcasts the `workspace` and `workspacev2` twin
/// lines milliseconds apart, and a twin arriving while the signal is still
/// pending coalesces into the raise already scheduled instead of starting a
/// second wake schedule — the late re-raise that hid a fresh summon. Once a
/// pass has taken the signal, the next switch raises again.
fn raise_pending(changed: &AtomicBool) -> bool {
    changed
        .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
        .is_ok()
}

/// Runs the wake schedule off the reader thread: wake now, then at each retry
/// delay, then exit. The schedule outlives a raise by ~1.5 s; performing it
/// on the reader would block the socket for that long and delay every event
/// behind it — including the twin line of the very switch that raised.
/// Workspace switches are rare, so a short-lived thread per raise beats a
/// standing waker. A failed spawn degrades to the documented fallback: the
/// pending signal waits for the next frame the window gets.
fn spawn_wake_schedule(wake: WakeSignal, stopping: Arc<AtomicBool>) {
    let schedule = thread::Builder::new()
        .name("rappel-workspace-wake".to_owned())
        .spawn(move || {
            wake();
            for delay in WAKE_RETRIES {
                if !platform::sleep_unless_stopped(delay, &stopping) {
                    return;
                }
                wake();
            }
        });
    if let Err(error) = schedule {
        tracing::error!("workspace watcher could not schedule the wake retries: {error}");
    }
}

/// The watcher thread, its pending signal and its stop flag behind
/// [`crate::LinuxShell`]'s start and shutdown.
pub(crate) struct WorkspaceWatcher {
    changed: Arc<AtomicBool>,
    stopping: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl Drop for WorkspaceWatcher {
    fn drop(&mut self) {
        self.shutdown();
    }
}

impl WorkspaceWatcher {
    /// Spawns the watcher thread. The thread connects on its own; a failure
    /// there is logged on the watcher thread and the signal simply never
    /// fires — it reaches the caller only as a failed spawn.
    pub(crate) fn start(wake: WakeSignal, event_socket: PathBuf) -> Result<Self, std::io::Error> {
        Self::start_with(wake, event_socket, None)
    }

    /// The gate-injecting construction the contract tests use: same watcher,
    /// plus a counter of the lines the reader consumed, so a test can observe
    /// the reader's progress while the wake schedule runs. Production never
    /// reads the counter.
    #[cfg(test)]
    pub(crate) fn start_with_line_probe(
        wake: WakeSignal,
        event_socket: PathBuf,
    ) -> Result<(Self, Arc<AtomicUsize>), std::io::Error> {
        let processed = Arc::new(AtomicUsize::new(0));
        let watcher = Self::start_with(wake, event_socket, Some(Arc::clone(&processed)))?;
        Ok((watcher, processed))
    }

    fn start_with(
        wake: WakeSignal,
        event_socket: PathBuf,
        processed: Option<Arc<AtomicUsize>>,
    ) -> Result<Self, std::io::Error> {
        let changed = Arc::new(AtomicBool::new(false));
        let stopping = Arc::new(AtomicBool::new(false));
        let thread_changed = Arc::clone(&changed);
        let thread_stopping = Arc::clone(&stopping);
        let thread = thread::Builder::new()
            .name("rappel-workspace-watch".to_owned())
            .spawn(move || {
                run(
                    event_socket,
                    wake,
                    thread_changed,
                    thread_stopping,
                    processed,
                )
            })?;
        Ok(Self {
            changed,
            stopping,
            thread: Some(thread),
        })
    }

    /// Takes one workspace-change signal raised by the watcher thread, if
    /// any.
    pub(crate) fn try_take_change(&self) -> bool {
        take_change(&self.changed)
    }

    /// Stop-then-join; repeated calls do nothing.
    pub(crate) fn shutdown(&mut self) {
        self.stopping.store(true, Ordering::Release);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

/// The watcher thread: read the broadcast until the stop flag, a clean end of
/// the broadcast, or a read failure. Every failure here logs its one ERROR and
/// stops the thread; the degradation is the same in each case — a missed
/// signal leaves the hide to whatever frame the compositor gives the window,
/// exactly as before the watcher existed.
fn run(
    event_socket: PathBuf,
    wake: WakeSignal,
    changed: Arc<AtomicBool>,
    stopping: Arc<AtomicBool>,
    processed: Option<Arc<AtomicUsize>>,
) {
    let stream = match UnixStream::connect(&event_socket) {
        Ok(stream) => stream,
        Err(error) => {
            tracing::error!("workspace watcher could not connect to the event socket: {error}");
            return;
        }
    };
    if let Err(error) = stream.set_read_timeout(Some(READ_POLL)) {
        tracing::error!("workspace watcher could not set its read timeout: {error}");
        return;
    }
    let mut reader = BufReader::new(stream);
    let mut line = String::new();
    while !stopping.load(Ordering::Acquire) {
        line.clear();
        match reader.read_line(&mut line) {
            // The broadcast ended cleanly: nothing left to watch.
            Ok(0) => return,
            Ok(_) => {
                if let Some(processed) = &processed {
                    processed.fetch_add(1, Ordering::Relaxed);
                }
                // Only an absent→present transition raises: the reader never
                // blocks on the wake schedule, and a twin line arriving while
                // the signal is pending coalesces into the raise already
                // scheduled.
                if is_workspace_change(&line) && raise_pending(&changed) {
                    spawn_wake_schedule(wake.clone(), Arc::clone(&stopping));
                }
            }
            Err(error) if error.kind() == ErrorKind::WouldBlock => {}
            Err(error) => {
                tracing::error!("workspace watcher connection lost: {error}");
                return;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::io::Write;
    use std::os::unix::net::UnixListener;
    use std::path::Path;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    use std::time::{Duration, Instant};

    use super::{
        WakeSignal, WorkspaceWatcher, event_socket_path, is_workspace_change, raise_pending,
        take_change,
    };

    #[test]
    fn a_workspace_change_event_qualifies_for_the_change_signal() {
        // The live probe on the switch recorded both forms together; either
        // one alone announces the change, so both qualify.
        for line in ["workspace>>3\n", "workspacev2>>3,0\n"] {
            assert!(is_workspace_change(line), "{line:?}");
        }
    }

    #[test]
    fn a_window_focus_or_layout_event_does_not_qualify_for_the_change_signal() {
        // Focus and layout churn fires on every window change; the window
        // keeps running frames there, so the signal would be noise. A window
        // move changes where a window sits, not the active workspace — and
        // the shell's own hide and summon moves broadcast it too, so
        // qualifying them would feed the hide and summon their own signal.
        for line in [
            "activewindow>>com.example.App,window title\n",
            "activewindowv2>>7f0000\n",
            "activelayout>>hl-virtual-keyboard,English (US)\n",
            "openwindow>>7f0000,com.example.App,window title\n",
            "movewindow>>7f0000,2,com.example.App,window title\n",
        ] {
            assert!(!is_workspace_change(line), "{line:?}");
        }
    }

    #[test]
    fn a_malformed_event_line_does_not_qualify_for_the_change_signal() {
        for line in ["", "\n", "workspace", "garbage", ">>3\n"] {
            assert!(!is_workspace_change(line), "{line:?}");
        }
    }

    #[test]
    fn the_event_socket_path_sits_beside_the_command_socket() {
        assert_eq!(
            event_socket_path(Path::new("/run/user/1000/hypr/sig/.socket.sock")),
            Path::new("/run/user/1000/hypr/sig/.socket2.sock")
        );
    }

    #[test]
    fn a_stored_change_is_taken_exactly_once() {
        let changed = AtomicBool::new(true);
        assert!(take_change(&changed));
        assert!(!take_change(&changed));
    }

    #[test]
    fn no_stored_change_reports_no_change() {
        let changed = AtomicBool::new(false);
        assert!(!take_change(&changed));
    }

    #[test]
    fn a_twin_line_does_not_raise_again_while_the_change_is_still_pending() {
        // The twin broadcast lines announce one switch: the first transitions
        // the signal from absent to present, and the twin arriving while the
        // signal is pending coalesces into that raise instead of starting a
        // second one. Once a pass has taken the signal, the next switch
        // raises again.
        let changed = AtomicBool::new(false);
        assert!(raise_pending(&changed), "the first line must raise");
        assert!(
            !raise_pending(&changed),
            "a pending signal must not re-raise"
        );
        assert!(take_change(&changed));
        assert!(raise_pending(&changed), "a taken signal must raise again");
    }

    #[test]
    fn the_reader_keeps_reading_while_the_wake_schedule_still_runs() {
        // The live switch broadcasts the `workspace` and `workspacev2` twin
        // lines milliseconds apart. The wake retries run for ~1.5 s after a
        // raise; a reader that performs them itself blocks that long and
        // consumes the twin line late — the late re-raise that hid a fresh
        // summon. The reader must consume both lines promptly instead.
        let dir =
            std::env::temp_dir().join(format!("rappel-watch-nodelay-test-{}", std::process::id()));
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
        let (mut watcher, processed) =
            WorkspaceWatcher::start_with_line_probe(wake, event_socket.clone())
                .expect("start watcher");

        // Accept the watcher's connection within a deadline.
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

        // Line 1 of the twin broadcast: raises the signal and starts the
        // ~1.5 s wake schedule.
        stream
            .write_all(b"workspace>>3\n")
            .expect("write the first line");
        let wake_deadline = Instant::now() + Duration::from_secs(2);
        while wakes.load(Ordering::SeqCst) == 0 {
            assert!(
                Instant::now() < wake_deadline,
                "the raise never woke the frame loop"
            );
            std::thread::sleep(Duration::from_millis(10));
        }

        // The twin line arrives 100 ms into the schedule — well inside its
        // ~1.5 s run.
        std::thread::sleep(Duration::from_millis(100));
        stream
            .write_all(b"workspacev2>>3,0\n")
            .expect("write the twin line");

        // The key regression: the reader consumes the twin line while the
        // schedule still runs. The bound is generous but far below the ~1.5 s
        // the schedule occupies — a reader performing the wakes itself would
        // still be asleep here. Wall-clock timing is unavoidable: the
        // regression is precisely a delay of that size.
        let consume_deadline = Instant::now() + Duration::from_millis(750);
        while processed.load(Ordering::SeqCst) < 2 {
            assert!(
                Instant::now() < consume_deadline,
                "the reader delayed past the wake schedule"
            );
            std::thread::sleep(Duration::from_millis(10));
        }

        // The signal is raised and still pending for the frame loop to take.
        assert!(watcher.try_take_change());

        watcher.shutdown();
        let _ = std::fs::remove_file(&event_socket);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
