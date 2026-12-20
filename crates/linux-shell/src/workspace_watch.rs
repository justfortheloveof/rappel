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
//! The same reader also classifies every line as a special-workspace event —
//! the dedicated special workspace becoming or ceasing to be active — and
//! keeps the latest one in a last-wins slot, so a drain yields at most one
//! exposure or concealment edge for the frame loop, whatever order the twin
//! broadcast lines arrive in.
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
//! judges each line. A connect failure, read error or clean end of the
//! broadcast is a connection loss: the thread logs one ERROR for that outage
//! and reconnects to the same socket on a growing backoff until it is stopped,
//! resuming the same signals once the compositor is back. A normal shutdown
//! is silent and interrupts a backoff wait promptly.

use std::io::{BufRead, BufReader, ErrorKind};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use rappel_core::WakeSignal;

use crate::ipc::{SpecialEvent, classify_special_event};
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

/// Locks the special-event slot, surviving a panic that poisoned it: the
/// stored event stays readable for the take side, exactly as a failed
/// watcher degrades to the next frame the window gets.
fn lock_special(special: &Mutex<Option<SpecialEvent>>) -> MutexGuard<'_, Option<SpecialEvent>> {
    special
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// Stores the latest classified special-workspace event, last-wins: each
/// line overwrites the stored one, so an opening followed by a closing in the
/// same drain window ends as closed, and the reverse ends as opened. One slot
/// carries the ordering — two independent flags would lose it. Reports whether
/// this store transitioned the slot from absent to present: only a transition
/// starts a wake schedule, so the twin `activespecialv2` line arriving
/// milliseconds later coalesces into the schedule the first line already
/// started, exactly like the workspace-change twin.
fn record_special_event(special: &Mutex<Option<SpecialEvent>>, event: SpecialEvent) -> bool {
    let mut slot = lock_special(special);
    let transitioned = slot.is_none();
    *slot = Some(event);
    transitioned
}

/// Consumes the stored special-workspace event of the wanted kind, if any,
/// reporting whether the take found one. An event of the other kind stays
/// stored for its own take: the exposure and concealment takes together drain
/// one event exactly once, in whatever order they arrive.
fn take_special_event(special: &Mutex<Option<SpecialEvent>>, wanted: SpecialEvent) -> bool {
    let mut slot = lock_special(special);
    if *slot == Some(wanted) {
        *slot = None;
        true
    } else {
        false
    }
}

/// Takes the stored special-workspace event as the window-exposure edge, if
/// it is an opening; a closing stays stored for the concealment take.
fn take_exposed(special: &Mutex<Option<SpecialEvent>>) -> bool {
    take_special_event(special, SpecialEvent::Opened)
}

/// Takes the stored special-workspace event as the window-concealment edge,
/// if it is a closing; an opening stays stored for the exposure take.
fn take_concealed(special: &Mutex<Option<SpecialEvent>>) -> bool {
    take_special_event(special, SpecialEvent::Closed)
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

/// The watcher thread, its pending signals and its stop flag behind
/// [`crate::LinuxShell`]'s start and shutdown.
pub(crate) struct WorkspaceWatcher {
    changed: Arc<AtomicBool>,
    /// The latest special-workspace event, last-wins: every classified
    /// `activespecial` line overwrites it, and the frame loop drains it
    /// through the exposure and concealment takes.
    special: Arc<Mutex<Option<SpecialEvent>>>,
    stopping: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl Drop for WorkspaceWatcher {
    fn drop(&mut self) {
        self.shutdown();
    }
}

impl WorkspaceWatcher {
    /// Spawns the watcher thread. The thread connects on its own; a failed
    /// connection is logged once on the watcher thread and retried with the
    /// shared backoff until the thread is stopped — it reaches the caller only
    /// as a failed spawn.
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
        let special = Arc::new(Mutex::new(None));
        let stopping = Arc::new(AtomicBool::new(false));
        let thread_changed = Arc::clone(&changed);
        let thread_special = Arc::clone(&special);
        let thread_stopping = Arc::clone(&stopping);
        let thread = thread::Builder::new()
            .name("rappel-workspace-watch".to_owned())
            .spawn(move || {
                run(
                    event_socket,
                    wake,
                    thread_changed,
                    thread_special,
                    thread_stopping,
                    processed,
                )
            })?;
        Ok(Self {
            changed,
            special,
            stopping,
            thread: Some(thread),
        })
    }

    /// Takes one workspace-change signal raised by the watcher thread, if
    /// any.
    pub(crate) fn try_take_change(&self) -> bool {
        take_change(&self.changed)
    }

    /// Takes one window-exposure signal raised by the watcher thread, if any:
    /// the stored special-workspace event is an opening. A closing event stays
    /// stored for the concealment take.
    pub(crate) fn try_take_exposed(&self) -> bool {
        take_exposed(&self.special)
    }

    /// Takes one window-concealment signal raised by the watcher thread, if
    /// any: the stored special-workspace event is a closing. An opening event
    /// stays stored for the exposure take.
    pub(crate) fn try_take_concealed(&self) -> bool {
        take_concealed(&self.special)
    }

    /// Stop-then-join; repeated calls do nothing.
    pub(crate) fn shutdown(&mut self) {
        self.stopping.store(true, Ordering::Release);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

/// The watcher thread: keep the broadcast subscription alive until the stop
/// flag. A failed connect, read error or clean end of the broadcast enters the
/// same reconnect loop on the same socket path: the loss logs one ERROR, the
/// backoff grows between retries, and a later loss after a successful
/// reconnect announces itself anew. Every outage leaves the existing pending
/// signals and wake schedule untouched.
fn run(
    event_socket: PathBuf,
    wake: WakeSignal,
    changed: Arc<AtomicBool>,
    special: Arc<Mutex<Option<SpecialEvent>>>,
    stopping: Arc<AtomicBool>,
    processed: Option<Arc<AtomicUsize>>,
) {
    let mut backoff = platform::INITIAL_BACKOFF;
    // One ERROR per loss occurrence; the retries that follow stay quiet. A
    // successful connection closes the occurrence, so the next loss announces
    // itself anew.
    let mut loss_announced = false;

    while !stopping.load(Ordering::Acquire) {
        let stream = match UnixStream::connect(&event_socket) {
            Ok(stream) => stream,
            Err(error) => {
                if should_announce_loss(&mut loss_announced, &stopping) {
                    tracing::error!(
                        "workspace watcher could not connect to the event socket: {error}"
                    );
                }
                if !wait_backoff(&mut backoff, &stopping) {
                    return;
                }
                continue;
            }
        };

        if let Err(error) = stream.set_read_timeout(Some(READ_POLL)) {
            if should_announce_loss(&mut loss_announced, &stopping) {
                tracing::error!("workspace watcher connection lost: {error}");
            }
            if !wait_backoff(&mut backoff, &stopping) {
                return;
            }
            continue;
        }

        backoff = platform::INITIAL_BACKOFF;
        loss_announced = false;
        let mut reader = BufReader::new(stream);
        let mut line = String::new();
        loop {
            if stopping.load(Ordering::Acquire) {
                return;
            }
            line.clear();
            match reader.read_line(&mut line) {
                Ok(0) => {
                    // The broadcast ended cleanly — still a connection loss.
                    if should_announce_loss(&mut loss_announced, &stopping) {
                        tracing::error!(
                            "workspace watcher connection lost: the event socket ended"
                        );
                    }
                    break;
                }
                Ok(_) => {
                    if stopping.load(Ordering::Acquire) {
                        return;
                    }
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
                    // Every line also runs through the special-workspace
                    // classification: the latest event wins the slot, and only an
                    // absent→present store starts a wake schedule, so the twin
                    // `activespecialv2` line coalesces into the raise the first
                    // line already scheduled — the same rule the change signal
                    // follows.
                    if let Some(event) = classify_special_event(&line)
                        && record_special_event(&special, event)
                    {
                        spawn_wake_schedule(wake.clone(), Arc::clone(&stopping));
                    }
                }
                Err(error) if error.kind() == ErrorKind::WouldBlock => {}
                Err(error) => {
                    if stopping.load(Ordering::Acquire) {
                        return;
                    }
                    if should_announce_loss(&mut loss_announced, &stopping) {
                        tracing::error!("workspace watcher connection lost: {error}");
                    }
                    break;
                }
            }
        }

        if !wait_backoff(&mut backoff, &stopping) {
            return;
        }
    }
}

/// Reports whether this loss occurrence still needs its one ERROR: the first
/// loss of an outage announces itself, later retries stay quiet, and a stop
/// suppresses the log so normal shutdown is silent.
fn should_announce_loss(loss_announced: &mut bool, stopping: &AtomicBool) -> bool {
    if *loss_announced || stopping.load(Ordering::Acquire) {
        return false;
    }
    *loss_announced = true;
    true
}

/// Sleeps one reconnect backoff step in stoppable slices and doubles it for the
/// next attempt, capped at the shared maximum. Returns false when the stop flag
/// was raised during the wait.
fn wait_backoff(backoff: &mut Duration, stopping: &AtomicBool) -> bool {
    let delay = *backoff;
    *backoff = (*backoff * 2).min(platform::MAX_BACKOFF);
    platform::sleep_unless_stopped(delay, stopping)
}

#[cfg(test)]
mod tests {
    use std::io::Write;
    use std::os::unix::net::{UnixListener, UnixStream};
    use std::path::{Path, PathBuf};
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    use std::sync::{Arc, Mutex};
    use std::time::{Duration, Instant};

    use crate::ipc::SpecialEvent;

    use super::{
        WakeSignal, WorkspaceWatcher, event_socket_path, is_workspace_change, raise_pending,
        record_special_event, take_change, take_concealed, take_exposed,
    };

    /// A per-test temp event-socket path, never the live Hyprland socket.
    fn temp_event_socket(test: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("rappel-watch-{test}-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("temp dir");
        let event_socket = dir.join(".socket2.sock");
        let _ = std::fs::remove_file(&event_socket);
        event_socket
    }

    /// A stand-in event socket on a per-test temp path — never the live
    /// Hyprland socket: a test must never touch the real compositor. The
    /// listener is nonblocking so the accept loop polls it against a
    /// deadline.
    fn stand_in_event_socket(test: &str) -> (PathBuf, UnixListener) {
        let event_socket = temp_event_socket(test);
        let listener = UnixListener::bind(&event_socket).expect("bind event socket");
        listener
            .set_nonblocking(true)
            .expect("nonblocking listener");
        (event_socket, listener)
    }

    /// Accepts the watcher's connection within a five-second deadline.
    fn accept_watcher(listener: &UnixListener) -> UnixStream {
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            match listener.accept() {
                Ok((stream, _)) => return stream,
                Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                    assert!(
                        Instant::now() < deadline,
                        "the watcher never connected to the event socket"
                    );
                    std::thread::sleep(Duration::from_millis(10));
                }
                Err(error) => panic!("accept failed: {error}"),
            }
        }
    }

    /// A `WakeSignal` that counts the wakes, so a test can observe the wake
    /// schedule the same way the frame loop experiences it.
    fn counted_wake() -> (WakeSignal, Arc<AtomicUsize>) {
        let wakes = Arc::new(AtomicUsize::new(0));
        let counted = Arc::clone(&wakes);
        let wake: WakeSignal = Arc::new(move || {
            counted.fetch_add(1, Ordering::SeqCst);
        });
        (wake, wakes)
    }

    /// Waits until the reader has consumed `lines` lines, so the assertions
    /// that follow judge a fully processed state rather than a race.
    fn wait_for_lines(processed: &AtomicUsize, lines: usize) {
        let deadline = Instant::now() + Duration::from_secs(2);
        while processed.load(Ordering::SeqCst) < lines {
            assert!(
                Instant::now() < deadline,
                "the reader never consumed {lines} line(s)"
            );
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    #[test]
    fn a_workspace_change_event_qualifies_for_the_change_signal() {
        // The switch contract broadcasts both forms together; either one
        // alone announces the change, so both qualify.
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
    fn an_opened_special_event_is_taken_as_the_exposure_exactly_once() {
        let special = Mutex::new(Some(SpecialEvent::Opened));
        // The concealment take consulted first must leave the opening stored.
        assert!(!take_concealed(&special));
        assert!(take_exposed(&special));
        assert!(!take_exposed(&special));
    }

    #[test]
    fn a_closed_special_event_is_taken_as_the_concealment_exactly_once() {
        let special = Mutex::new(Some(SpecialEvent::Closed));
        // The exposure take consulted first must leave the closing stored.
        assert!(!take_exposed(&special));
        assert!(take_concealed(&special));
        assert!(!take_concealed(&special));
    }

    #[test]
    fn no_stored_special_event_reports_no_exposure_and_no_concealment() {
        let special = Mutex::new(None);
        assert!(!take_exposed(&special));
        assert!(!take_concealed(&special));
    }

    #[test]
    fn the_latest_special_event_wins_whatever_the_order() {
        // One drain window, opening then closing: the window ends concealed —
        // a single last-wins slot keeps the ordering the two takes act on.
        let special = Mutex::new(None);
        assert!(record_special_event(&special, SpecialEvent::Opened));
        assert!(!record_special_event(&special, SpecialEvent::Closed));
        assert!(!take_exposed(&special));
        assert!(take_concealed(&special));

        // The reverse order ends exposed.
        let special = Mutex::new(None);
        record_special_event(&special, SpecialEvent::Closed);
        record_special_event(&special, SpecialEvent::Opened);
        assert!(take_exposed(&special));
        assert!(!take_concealed(&special));
    }

    #[test]
    fn a_twin_special_line_coalesces_into_the_pending_event() {
        // The twin broadcast lines announce one opening: the first transitions
        // the slot from absent to present, and the twin arriving while the
        // event is still stored coalesces into it instead of starting a second
        // wake schedule. Once a take has drained the slot, the next line
        // transitions again.
        let special = Mutex::new(None);
        assert!(record_special_event(&special, SpecialEvent::Opened));
        assert!(
            !record_special_event(&special, SpecialEvent::Opened),
            "a pending event must not re-raise"
        );
        assert!(take_exposed(&special));
        assert!(
            record_special_event(&special, SpecialEvent::Opened),
            "a taken slot must raise again"
        );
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

    #[test]
    fn an_open_special_event_line_exposes_the_window_from_the_event_socket() {
        // The live exposure fired the `activespecial` line and its
        // `activespecialv2` twin together; pin the verbatim shapes. The twin
        // coalesces into the single pending event: one exposure, taken
        // exactly once — and the exposure wakes the frame loop the same way a
        // workspace change does.
        let (event_socket, listener) = stand_in_event_socket("exposed");
        let (wake, wakes) = counted_wake();
        let (mut watcher, processed) =
            WorkspaceWatcher::start_with_line_probe(wake, event_socket.clone())
                .expect("start watcher");
        let mut stream = accept_watcher(&listener);

        stream
            .write_all(b"activespecial>>special:rappel,eDP-1\n")
            .expect("write the opening line");
        stream
            .write_all(b"activespecialv2>>-96,special:rappel,eDP-1\n")
            .expect("write the twin line");
        wait_for_lines(&processed, 2);

        // Twin coalescing: both open lines leave a single exposure, and the
        // exposure is taken exactly once.
        assert!(watcher.try_take_exposed());
        assert!(!watcher.try_take_exposed());
        assert!(!watcher.try_take_concealed());

        // The safety-net wakes fire too; the first one lands with the raise.
        let wake_deadline = Instant::now() + Duration::from_millis(500);
        while wakes.load(Ordering::SeqCst) == 0 {
            assert!(
                Instant::now() < wake_deadline,
                "the exposure never woke the frame loop"
            );
            std::thread::sleep(Duration::from_millis(10));
        }

        watcher.shutdown();
        let _ = std::fs::remove_file(&event_socket);
        let _ = std::fs::remove_dir_all(event_socket.parent().expect("temp dir"));
    }

    #[test]
    fn a_close_special_event_line_conceals_the_window_from_the_event_socket() {
        // The live close fired the empty-field forms of both lines together;
        // the twin coalesces into the single pending event: one concealment,
        // taken exactly once, and no exposure ever raised.
        let (event_socket, listener) = stand_in_event_socket("concealed");
        let (wake, _wakes) = counted_wake();
        let (mut watcher, processed) =
            WorkspaceWatcher::start_with_line_probe(wake, event_socket.clone())
                .expect("start watcher");
        let mut stream = accept_watcher(&listener);

        stream
            .write_all(b"activespecial>>,eDP-1\n")
            .expect("write the closing line");
        stream
            .write_all(b"activespecialv2>>,eDP-1\n")
            .expect("write the twin line");
        wait_for_lines(&processed, 2);

        assert!(watcher.try_take_concealed());
        assert!(!watcher.try_take_concealed());
        assert!(!watcher.try_take_exposed());

        watcher.shutdown();
        let _ = std::fs::remove_file(&event_socket);
        let _ = std::fs::remove_dir_all(event_socket.parent().expect("temp dir"));
    }

    #[test]
    fn the_last_special_line_before_a_take_wins() {
        // An opening followed by a closing before the take ends concealed;
        // the reverse order ends exposed. Last-wins is the ordering contract
        // the frame loop's hide and show judgements ride on.
        let (event_socket, listener) = stand_in_event_socket("last-wins");
        let (wake, _wakes) = counted_wake();
        let (mut watcher, processed) =
            WorkspaceWatcher::start_with_line_probe(wake, event_socket.clone())
                .expect("start watcher");
        let mut stream = accept_watcher(&listener);

        stream
            .write_all(b"activespecial>>special:rappel,eDP-1\n")
            .expect("write the opening line");
        stream
            .write_all(b"activespecial>>,eDP-1\n")
            .expect("write the closing line");
        wait_for_lines(&processed, 2);

        assert!(!watcher.try_take_exposed());
        assert!(watcher.try_take_concealed());
        assert!(!watcher.try_take_concealed());

        // The reverse order ends exposed.
        stream
            .write_all(b"activespecial>>,eDP-1\n")
            .expect("write the closing line");
        stream
            .write_all(b"activespecial>>special:rappel,eDP-1\n")
            .expect("write the opening line");
        wait_for_lines(&processed, 4);

        assert!(watcher.try_take_exposed());
        assert!(!watcher.try_take_exposed());
        assert!(!watcher.try_take_concealed());

        watcher.shutdown();
        let _ = std::fs::remove_file(&event_socket);
        let _ = std::fs::remove_dir_all(event_socket.parent().expect("temp dir"));
    }

    #[test]
    fn a_clean_end_of_the_broadcast_reconnects_and_delivers_events() {
        // The broadcast ending cleanly is a connection loss, not a reason to
        // stop watching: the watcher reconnects to the same socket, keeps the
        // pending change it already stored, and delivers the next lines.
        let (event_socket, listener) = stand_in_event_socket("eof-reconnect");
        let (wake, wakes) = counted_wake();
        let (mut watcher, processed) =
            WorkspaceWatcher::start_with_line_probe(wake, event_socket.clone())
                .expect("start watcher");
        let mut stream = accept_watcher(&listener);

        stream
            .write_all(b"workspace>>2\n")
            .expect("write the first workspace line");
        wait_for_lines(&processed, 1);

        // Close the connection: the watcher sees a clean end of the broadcast.
        drop(stream);

        let mut stream = accept_watcher(&listener);
        stream
            .write_all(b"activespecial>>special:rappel,eDP-1\n")
            .expect("write a special line after reconnect");
        wait_for_lines(&processed, 2);

        // The change pending before the loss is still pending, and the line
        // delivered after the reconnect classified as an exposure.
        assert!(watcher.try_take_change());
        assert!(!watcher.try_take_change());
        assert!(watcher.try_take_exposed());
        assert!(!watcher.try_take_exposed());
        assert!(!watcher.try_take_concealed());

        stream
            .write_all(b"workspace>>3\n")
            .expect("write a workspace line after reconnect");
        wait_for_lines(&processed, 3);
        assert!(watcher.try_take_change());
        assert!(!watcher.try_take_change());

        let wake_deadline = Instant::now() + Duration::from_millis(500);
        while wakes.load(Ordering::SeqCst) == 0 {
            assert!(
                Instant::now() < wake_deadline,
                "the reconnect event never woke the frame loop"
            );
            std::thread::sleep(Duration::from_millis(10));
        }

        watcher.shutdown();
        let _ = std::fs::remove_file(&event_socket);
        let _ = std::fs::remove_dir_all(event_socket.parent().expect("temp dir"));
    }

    #[test]
    fn an_initial_connect_failure_retries_until_the_socket_appears() {
        // The socket is absent when the watcher starts: the first connect
        // fails, the watcher retries on its backoff and connects once the
        // stand-in socket is bound, then delivers classified events.
        let event_socket = temp_event_socket("initial-fail");

        let (wake, _wakes) = counted_wake();
        let (mut watcher, processed) =
            WorkspaceWatcher::start_with_line_probe(wake, event_socket.clone())
                .expect("start watcher");

        // Let the immediate first attempt fail and enter the backoff.
        std::thread::sleep(Duration::from_millis(150));

        let listener = UnixListener::bind(&event_socket).expect("bind event socket");
        listener
            .set_nonblocking(true)
            .expect("nonblocking listener");
        let mut stream = accept_watcher(&listener);

        stream
            .write_all(b"workspace>>4\n")
            .expect("write the workspace line");
        wait_for_lines(&processed, 1);

        assert!(watcher.try_take_change());
        assert!(!watcher.try_take_change());

        watcher.shutdown();
        let _ = std::fs::remove_file(&event_socket);
        let _ = std::fs::remove_dir_all(event_socket.parent().expect("temp dir"));
    }

    #[test]
    fn shutdown_during_backoff_returns_promptly_without_signals() {
        // The socket can never be reached, so the watcher spends its time in
        // the growing backoff. Shutdown must interrupt the wait promptly and
        // leave every signal absent.
        let event_socket = temp_event_socket("backoff-stop");

        let (wake, _wakes) = counted_wake();
        let (mut watcher, _processed) =
            WorkspaceWatcher::start_with_line_probe(wake, event_socket.clone())
                .expect("start watcher");

        // Let several failed attempts grow the backoff well past the slice.
        std::thread::sleep(Duration::from_millis(850));

        let started = Instant::now();
        watcher.shutdown();
        assert!(
            started.elapsed() < Duration::from_millis(300),
            "shutdown waited out the reconnect backoff"
        );

        assert!(!watcher.try_take_change());
        assert!(!watcher.try_take_exposed());
        assert!(!watcher.try_take_concealed());
        let _ = std::fs::remove_file(&event_socket);
        let _ = std::fs::remove_dir_all(event_socket.parent().expect("temp dir"));
    }

    #[test]
    fn unrelated_special_lines_leave_the_special_event_state_untouched() {
        // A special workspace of another name is not this app's business, and
        // the workspace-change, focus and window-move events classify
        // elsewhere: none of them may touch the special-event slot.
        let (event_socket, listener) = stand_in_event_socket("untouched");
        let (wake, _wakes) = counted_wake();
        let (mut watcher, processed) =
            WorkspaceWatcher::start_with_line_probe(wake, event_socket.clone())
                .expect("start watcher");
        let mut stream = accept_watcher(&listener);

        for line in [
            "activespecial>>special:other,eDP-1\n",
            "activespecialv2>>-96,special:other,eDP-1\n",
            "workspace>>3\n",
            "activewindow>>com.example.App,window title\n",
            "movewindow>>7f0000,2,com.example.App,window title\n",
        ] {
            stream
                .write_all(line.as_bytes())
                .expect("write the event line");
        }
        wait_for_lines(&processed, 5);

        assert!(!watcher.try_take_exposed());
        assert!(!watcher.try_take_concealed());
        // The workspace-change path still works alongside: the `workspace`
        // line raised its own signal, untouched by the special-event addition.
        assert!(watcher.try_take_change());

        watcher.shutdown();
        let _ = std::fs::remove_file(&event_socket);
        let _ = std::fs::remove_dir_all(event_socket.parent().expect("temp dir"));
    }
}
