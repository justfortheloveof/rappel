//! Platform-independent clipboard thread supervision.
//!
//! The Win32 monitor and clipboard operations sit behind small ports so the
//! startup, stop and wake behaviour runs unchanged on the host with scripted
//! fakes.

use std::panic::{self, AssertUnwindSafe};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender, SyncSender};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use rappel_core::{CapturedContent, RestoreOutcome, ShellError, WakeSignal};

use super::budget::SharedSizeBudget;
use super::capture_policy::TextDecoder;
use super::clock::{SystemClock, wait_until};
use super::echo::Sequence;
use super::mailbox::Mailbox;
use super::owner::{ClipboardObserver, Owner, OwnerOutputs, OwnerStartup};
use super::restore::{ClipboardWrite, RestoreFailure};
use super::timings::Timings;

/// Inputs the platform supplies when starting the clipboard threads.
pub(crate) struct ClipboardStart {
    pub(crate) wake: WakeSignal,
    pub(crate) budget: SharedSizeBudget,
    pub(crate) timings: Timings,
    pub(crate) initial_sequence: Sequence,
}

/// Creates monitors on the thread that will run them.
pub(crate) trait ClipboardMonitorPort {
    type Monitor: ClipboardMonitor;

    fn create(&mut self) -> Result<Self::Monitor, String>;
}

/// What one monitor wait delivered.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum MonitorSignal {
    /// The clipboard changed.
    Changed,
    /// The monitor was stopped by its stop handle.
    Stopped,
}

/// One live monitor; never moved off its thread.
pub(crate) trait ClipboardMonitor {
    type Stop: MonitorStop;

    fn stop_handle(&self) -> Self::Stop;

    /// Waits for the next notification; an error means the monitor was lost.
    fn next(&mut self) -> Result<MonitorSignal, String>;
}

/// Handle used from another thread to end the monitor wait.
pub(crate) trait MonitorStop: Send + 'static {
    fn stop(self);
}

/// The clipboard read, decode and write ports handed to the owner thread.
pub(crate) struct OwnerPorts<O, D, W> {
    observer: O,
    decoder: D,
    writer: W,
}

impl<O, D, W> OwnerPorts<O, D, W> {
    pub(crate) fn new(observer: O, decoder: D, writer: W) -> Self {
        Self {
            observer,
            decoder,
            writer,
        }
    }
}

/// Stop state shared by the adapter and the monitor thread.
///
/// Publishing a replacement stop handle and checking the stop flag happen under
/// the same lock, so shutdown cannot race with monitor recreation.
struct MonitorShutdown<S> {
    state: Mutex<MonitorShutdownState<S>>,
    changed: Condvar,
}

struct MonitorShutdownState<S> {
    stopping: bool,
    handle: Option<S>,
}

impl<S: MonitorStop> MonitorShutdown<S> {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            state: Mutex::new(MonitorShutdownState {
                stopping: false,
                handle: None,
            }),
            changed: Condvar::new(),
        })
    }

    fn lock(&self) -> MutexGuard<'_, MonitorShutdownState<S>> {
        self.state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// Starts shutdown, wakes any recovery wait and stops the live monitor.
    fn stop(&self) {
        let handle = {
            let mut state = self.lock();
            state.stopping = true;
            self.changed.notify_all();
            state.handle.take()
        };
        if let Some(handle) = handle {
            handle.stop();
        }
    }

    /// Installs a monitor's stop handle unless shutdown already began.
    ///
    /// When shutdown won the race, returns the rejected handle so the caller
    /// can stop it.
    fn publish(&self, handle: S) -> Result<(), S> {
        let mut state = self.lock();
        if state.stopping {
            return Err(handle);
        }
        state.handle = Some(handle);
        Ok(())
    }

    fn is_stopping(&self) -> bool {
        self.lock().stopping
    }

    /// Drops a lost monitor's stop handle without stopping it.
    fn clear(&self) {
        let stale = self.lock().handle.take();
        drop(stale);
    }

    /// Waits for the delay; returns false when shutdown interrupts the wait.
    fn wait_unless_stopped(&self, delay: Duration) -> bool {
        let deadline = Instant::now() + delay;
        let state = wait_until(
            &self.changed,
            self.lock(),
            deadline,
            Instant::now,
            |state| state.stopping,
        );
        !state.stopping
    }
}

const MONITOR_THREAD_NAME: &str = "rappel-clipboard-monitor";
const OWNER_THREAD_NAME: &str = "rappel-clipboard-owner";

#[derive(Clone, Copy)]
enum ClipboardThread {
    Monitor,
    Owner,
}

impl ClipboardThread {
    fn name(self) -> &'static str {
        match self {
            Self::Monitor => MONITOR_THREAD_NAME,
            Self::Owner => OWNER_THREAD_NAME,
        }
    }
}

#[derive(Clone, Copy, Default)]
struct CompletionState {
    monitor: bool,
    owner: bool,
}

impl CompletionState {
    fn all_done(self) -> bool {
        self.monitor && self.owner
    }

    fn is_done(self, thread: ClipboardThread) -> bool {
        match thread {
            ClipboardThread::Monitor => self.monitor,
            ClipboardThread::Owner => self.owner,
        }
    }
}

/// Records which clipboard threads ended, including by unwinding.
struct CompletionSignal {
    state: Mutex<CompletionState>,
    changed: Condvar,
}

impl CompletionSignal {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            state: Mutex::new(CompletionState::default()),
            changed: Condvar::new(),
        })
    }

    fn lock(&self) -> MutexGuard<'_, CompletionState> {
        self.state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    fn record(&self, thread: ClipboardThread) {
        let mut state = self.lock();
        match thread {
            ClipboardThread::Monitor => state.monitor = true,
            ClipboardThread::Owner => state.owner = true,
        }
        self.changed.notify_all();
    }

    /// Waits until both threads ended or the shared deadline passes.
    fn wait_for_all(&self, limit: Duration) {
        let deadline = Instant::now() + limit;
        drop(wait_until(
            &self.changed,
            self.lock(),
            deadline,
            Instant::now,
            |state| state.all_done(),
        ));
    }

    fn is_done(&self, thread: ClipboardThread) -> bool {
        self.lock().is_done(thread)
    }
}

/// Joins a thread that finished, or logs and drops a handle that missed the deadline.
fn finish_thread(
    completion: &CompletionSignal,
    handle: Option<JoinHandle<()>>,
    thread: ClipboardThread,
) {
    let Some(handle) = handle else {
        return;
    };
    if completion.is_done(thread) {
        let _ = handle.join();
    } else {
        tracing::error!(
            "clipboard thread {} did not stop before the shutdown limit",
            thread.name()
        );
        drop(handle);
    }
}

/// Marks one clipboard thread complete when it returns or unwinds.
struct CompletionGuard {
    signal: Arc<CompletionSignal>,
    thread: ClipboardThread,
}

impl CompletionGuard {
    fn new(signal: Arc<CompletionSignal>, thread: ClipboardThread) -> Self {
        Self { signal, thread }
    }
}

impl Drop for CompletionGuard {
    fn drop(&mut self) {
        self.signal.record(self.thread);
    }
}

type MonitorStopOf<M> = <<M as ClipboardMonitorPort>::Monitor as ClipboardMonitor>::Stop;

/// The clipboard threads and the Size budget they read, behind one handle.
pub(crate) struct ClipboardAdapter<M>
where
    M: ClipboardMonitorPort,
{
    mailbox: Mailbox,
    captures: Receiver<CapturedContent>,
    outcomes: Receiver<RestoreOutcome>,
    shutdown: Arc<MonitorShutdown<MonitorStopOf<M>>>,
    completion: Arc<CompletionSignal>,
    shutdown_limit: Duration,
    monitor: Option<JoinHandle<()>>,
    owner: Option<JoinHandle<()>>,
}

impl<M> Drop for ClipboardAdapter<M>
where
    M: ClipboardMonitorPort,
{
    fn drop(&mut self) {
        self.mailbox.stop();
        self.shutdown.stop();
        self.completion.wait_for_all(self.shutdown_limit);
        finish_thread(
            &self.completion,
            self.monitor.take(),
            ClipboardThread::Monitor,
        );
        finish_thread(&self.completion, self.owner.take(), ClipboardThread::Owner);
    }
}

impl<M> ClipboardAdapter<M>
where
    M: ClipboardMonitorPort + Send + 'static,
{
    pub(crate) fn start_with<O, D, W>(
        start: ClipboardStart,
        port: M,
        ports: OwnerPorts<O, D, W>,
    ) -> Result<Self, ShellError>
    where
        O: ClipboardObserver + Send + 'static,
        D: TextDecoder + Send + 'static,
        W: ClipboardWrite + Send + 'static,
    {
        let ClipboardStart {
            wake,
            budget,
            timings,
            initial_sequence,
        } = start;
        Self::start_with_owner_body(timings, port, move |thread| {
            run_owner(
                thread,
                OwnerRun {
                    budget,
                    wake,
                    startup: OwnerStartup {
                        initial_sequence,
                        timings,
                        clock: SystemClock,
                    },
                    ports,
                },
            )
        })
    }

    fn start_with_owner_body<F>(
        timings: Timings,
        port: M,
        owner_body: F,
    ) -> Result<Self, ShellError>
    where
        F: FnOnce(OwnerThread) + Send + 'static,
    {
        let (capture_tx, captures) = mpsc::channel();
        let (outcome_tx, outcomes) = mpsc::channel();
        let supervision: Supervision<MonitorStopOf<M>> = Supervision {
            mailbox: Mailbox::new(),
            shutdown: MonitorShutdown::new(),
            completion: CompletionSignal::new(),
            timings,
            dispatch: tracing::dispatcher::get_default(Clone::clone),
        };

        let monitor = supervision.start_monitor(port)?;
        let owner = match supervision.start_owner(capture_tx, outcome_tx, owner_body) {
            Ok(owner) => owner,
            Err(error) => {
                supervision.stop_threads(monitor);
                return Err(error);
            }
        };

        Ok(Self {
            mailbox: supervision.mailbox,
            captures,
            outcomes,
            shutdown: supervision.shutdown,
            completion: supervision.completion,
            shutdown_limit: supervision.timings.shutdown_limit,
            monitor: Some(monitor),
            owner: Some(owner),
        })
    }

    pub(crate) fn write(&self, content: CapturedContent) -> Result<(), ShellError> {
        self.mailbox.write(content)
    }

    pub(crate) fn try_take_capture(&mut self) -> Option<CapturedContent> {
        self.captures.try_recv().ok()
    }

    pub(crate) fn try_take_restore_outcome(&mut self) -> Option<RestoreOutcome> {
        self.outcomes.try_recv().ok()
    }
}

/// Shared plumbing the supervision threads start from.
struct Supervision<S> {
    mailbox: Mailbox,
    shutdown: Arc<MonitorShutdown<S>>,
    completion: Arc<CompletionSignal>,
    timings: Timings,
    dispatch: tracing::Dispatch,
}

impl<S: MonitorStop> Supervision<S> {
    fn start_monitor<M>(&self, port: M) -> Result<JoinHandle<()>, ShellError>
    where
        M: ClipboardMonitorPort + Send + 'static,
        <M as ClipboardMonitorPort>::Monitor: ClipboardMonitor<Stop = S>,
    {
        let (monitor_ready_tx, monitor_ready_rx) = mpsc::sync_channel(1);
        let monitor_mailbox = self.mailbox.clone();
        let monitor_dispatch = self.dispatch.clone();
        let monitor_shutdown = Arc::clone(&self.shutdown);
        let monitor_completion = Arc::clone(&self.completion);
        let timings = self.timings;
        let monitor = thread::Builder::new()
            .name(MONITOR_THREAD_NAME.to_owned())
            .spawn(move || {
                let _completion =
                    CompletionGuard::new(monitor_completion, ClipboardThread::Monitor);
                tracing::dispatcher::with_default(&monitor_dispatch, || {
                    run_monitor(
                        port,
                        monitor_mailbox,
                        timings,
                        monitor_shutdown,
                        monitor_ready_tx,
                    )
                })
            })
            .map_err(|err| ShellError::Monitor(err.to_string()))?;

        match await_ready(
            &monitor_ready_rx,
            self.timings.start_timeout,
            ShellError::Monitor,
        ) {
            StartupReport::Ready(Ok(())) => Ok(monitor),
            StartupReport::Ready(Err(message)) => {
                // The monitor reported its failure and returned.
                let _ = monitor.join();
                Err(ShellError::Monitor(message))
            }
            // A disconnected thread panicked or exited and can be joined. A
            // timed-out one may be stuck in creation with no stop handle.
            StartupReport::Exited(error) => {
                let _ = monitor.join();
                Err(error)
            }
            StartupReport::TimedOut(error) => Err(error),
        }
    }

    fn start_owner<F>(
        &self,
        captures: Sender<CapturedContent>,
        outcomes: Sender<RestoreOutcome>,
        owner_body: F,
    ) -> Result<JoinHandle<()>, ShellError>
    where
        F: FnOnce(OwnerThread) + Send + 'static,
    {
        let (owner_ready_tx, owner_ready_rx) = mpsc::sync_channel(1);
        let owner_dispatch = self.dispatch.clone();
        let owner_completion = Arc::clone(&self.completion);
        let thread = OwnerThread {
            mailbox: self.mailbox.clone(),
            captures,
            outcomes,
            ready: owner_ready_tx,
        };
        let owner = thread::Builder::new()
            .name(OWNER_THREAD_NAME.to_owned())
            .spawn(move || {
                let _completion = CompletionGuard::new(owner_completion, ClipboardThread::Owner);
                tracing::dispatcher::with_default(&owner_dispatch, || owner_body(thread))
            });
        let owner = match owner {
            Ok(owner) => owner,
            Err(err) => return Err(ShellError::Write(err.to_string())),
        };

        match await_ready(
            &owner_ready_rx,
            self.timings.start_timeout,
            ShellError::Write,
        ) {
            StartupReport::Ready(Ok(())) => Ok(owner),
            StartupReport::Ready(Err(message)) => {
                let _ = owner.join();
                Err(ShellError::Write(message))
            }
            // A disconnected thread panicked or exited and can be joined. A
            // timed-out one may still be stuck before reporting.
            StartupReport::Exited(error) => {
                let _ = owner.join();
                Err(error)
            }
            StartupReport::TimedOut(error) => Err(error),
        }
    }

    /// Signals the mailbox and monitor, then joins the monitor thread.
    fn stop_threads(&self, monitor: JoinHandle<()>) {
        self.mailbox.stop();
        self.shutdown.stop();
        let _ = monitor.join();
    }
}

/// Waits for a startup report without waiting forever on a panicked thread.
fn await_ready<T>(
    ready: &Receiver<Result<T, String>>,
    timeout: Duration,
    map: fn(String) -> ShellError,
) -> StartupReport<T> {
    match ready.recv_timeout(timeout) {
        Ok(report) => StartupReport::Ready(report),
        Err(RecvTimeoutError::Timeout) => {
            StartupReport::TimedOut(map("startup timed out".to_owned()))
        }
        Err(RecvTimeoutError::Disconnected) => {
            StartupReport::Exited(map("startup thread exited".to_owned()))
        }
    }
}

#[derive(Debug, Eq, PartialEq)]
enum StartupReport<T> {
    Ready(Result<T, String>),
    TimedOut(ShellError),
    Exited(ShellError),
}

/// The channels and readiness report one owner thread starts with.
struct OwnerThread {
    mailbox: Mailbox,
    captures: Sender<CapturedContent>,
    outcomes: Sender<RestoreOutcome>,
    ready: SyncSender<Result<(), String>>,
}

/// Everything one owner thread needs to run its loop.
struct OwnerRun<O, D, W> {
    budget: SharedSizeBudget,
    wake: WakeSignal,
    startup: OwnerStartup<SystemClock>,
    ports: OwnerPorts<O, D, W>,
}

/// `Monitor` is created here and never moved: its window belongs to this thread.
fn run_monitor<M>(
    mut port: M,
    mailbox: Mailbox,
    timings: Timings,
    shutdown: Arc<MonitorShutdown<<M::Monitor as ClipboardMonitor>::Stop>>,
    ready: SyncSender<Result<(), String>>,
) where
    M: ClipboardMonitorPort,
{
    let mut monitor = match port.create() {
        Ok(monitor) => monitor,
        Err(message) => {
            let _ = ready.send(Err(message));
            return;
        }
    };

    let stop = monitor.stop_handle();
    if let Err(stop) = shutdown.publish(stop) {
        stop.stop();
        return;
    }
    if ready.send(Ok(())).is_err() {
        shutdown.clear();
        return;
    }

    let mut backoff = Backoff::new(timings.monitor_initial_backoff, timings.monitor_max_backoff);
    loop {
        match next_signal(&mut monitor) {
            Ok(MonitorSignal::Changed) => {
                backoff.reset();
                mailbox.request_change();
            }
            Ok(MonitorSignal::Stopped) => return,
            Err(_) => {
                if shutdown.is_stopping() {
                    return;
                }
                tracing::error!("clipboard monitor lost");
                shutdown.clear();
                drop(monitor);
                let Some(replacement) = recover(&mut port, &mailbox, &shutdown, &mut backoff)
                else {
                    return;
                };
                monitor = replacement;
            }
        }
    }
}

/// Creates one recovery monitor, treating a panic as a failed attempt.
fn create_recovery_monitor<M>(port: &mut M) -> Result<M::Monitor, String>
where
    M: ClipboardMonitorPort,
{
    panic::catch_unwind(AssertUnwindSafe(|| port.create()))
        .unwrap_or_else(|_| Err("monitor creation panicked".to_owned()))
}

/// Waits for one monitor notification, treating a panic as a loss.
fn next_signal<M>(monitor: &mut M) -> Result<MonitorSignal, String>
where
    M: ClipboardMonitor,
{
    panic::catch_unwind(AssertUnwindSafe(|| monitor.next()))
        .unwrap_or_else(|_| Err("monitor panicked".to_owned()))
}

/// Recovery wait that doubles from an initial delay up to a cap.
struct Backoff {
    initial: Duration,
    delay: Duration,
    max: Duration,
}

impl Backoff {
    fn new(initial: Duration, max: Duration) -> Self {
        let initial = initial.min(max);
        Self {
            initial,
            delay: initial,
            max,
        }
    }

    /// Returns the wait for the next attempt and advances the following delay.
    fn next(&mut self) -> Duration {
        let delay = self.delay;
        self.delay = delay.saturating_mul(2).min(self.max);
        delay
    }

    /// Restores the initial wait after a monitor delivers a notification.
    fn reset(&mut self) {
        self.delay = self.initial;
    }
}

/// Recreates a lost monitor on this thread after an interruptible backoff wait.
fn recover<M>(
    port: &mut M,
    mailbox: &Mailbox,
    shutdown: &MonitorShutdown<<M::Monitor as ClipboardMonitor>::Stop>,
    backoff: &mut Backoff,
) -> Option<M::Monitor>
where
    M: ClipboardMonitorPort,
{
    loop {
        let delay = backoff.next();
        if !shutdown.wait_unless_stopped(delay) {
            return None;
        }
        let Ok(monitor) = create_recovery_monitor(port) else {
            continue;
        };
        let stop = match panic::catch_unwind(AssertUnwindSafe(|| monitor.stop_handle())) {
            Ok(stop) => stop,
            Err(_) => {
                drop(monitor);
                continue;
            }
        };
        match shutdown.publish(stop) {
            Ok(()) => {
                mailbox.request_change();
                return Some(monitor);
            }
            Err(stop) => {
                stop.stop();
                return None;
            }
        }
    }
}

/// Only this thread calls into the clipboard, reads or writes it and samples its
/// sequence number; the monitor only raises the mailbox change flag.
fn run_owner<O, D, W>(thread: OwnerThread, run: OwnerRun<O, D, W>)
where
    O: ClipboardObserver,
    D: TextDecoder,
    W: ClipboardWrite,
{
    let OwnerThread {
        mailbox,
        captures,
        outcomes,
        ready,
    } = thread;
    let OwnerRun {
        budget,
        wake,
        startup,
        ports,
    } = run;
    let outputs = ChannelOutputs {
        captures,
        outcomes,
        wake,
    };
    let outcome_reporter = outputs.outcomes.clone();
    let wake_reporter = Arc::clone(&outputs.wake);
    let _lease = mailbox.acquire_owner_with(move |outstanding| {
        tracing::error!("clipboard owner ended unexpectedly");
        for _ in 0..outstanding {
            if outcome_reporter.send(RestoreOutcome::Rejected).is_ok() {
                let wake = Arc::clone(&wake_reporter);
                let _ = panic::catch_unwind(AssertUnwindSafe(move || (wake)()));
            }
        }
    });
    if ready.send(Ok(())).is_err() {
        return;
    }

    let OwnerPorts {
        observer,
        decoder,
        writer,
    } = ports;
    let owner = Owner::new(mailbox, budget, observer, decoder, writer, outputs, startup);
    owner.run();
}

/// Sends captures and outcomes to polling receivers, logs failures content-free
/// and wakes the UI only after the corresponding queue accepted the item.
struct ChannelOutputs {
    captures: Sender<CapturedContent>,
    outcomes: Sender<RestoreOutcome>,
    wake: WakeSignal,
}

impl OwnerOutputs for ChannelOutputs {
    fn log_restore_failure(&mut self, failure: RestoreFailure) {
        match failure {
            RestoreFailure::Open => {
                tracing::error!("clipboard restore could not open the clipboard");
            }
            RestoreFailure::Empty => {
                tracing::error!("clipboard restore could not empty the clipboard");
            }
            RestoreFailure::Set(format_id) => {
                // A native format id names the failed write, never its bytes.
                tracing::error!(
                    format_id = format_id,
                    "clipboard restore could not write a clipboard format"
                );
            }
            RestoreFailure::Close => {
                tracing::error!("clipboard restore could not close the clipboard");
            }
        }
    }

    fn log_unreadable_copy(&mut self) {
        tracing::error!("clipboard copy could not be read");
    }

    fn queue_capture(&mut self, content: CapturedContent) -> bool {
        self.captures.send(content).is_ok()
    }

    fn queue_outcome(&mut self, outcome: RestoreOutcome) -> bool {
        self.outcomes.send(outcome).is_ok()
    }

    fn wake(&mut self) {
        (self.wake)();
    }
}

#[cfg(test)]
mod tests {
    use std::collections::VecDeque;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{Arc, Condvar, Mutex};
    use std::thread::{self, ThreadId};
    use std::time::{Duration, Instant};

    use rappel_core::{CapturedContent, RestoreOutcome, ShellError, SizeBudget, WakeSignal};

    use super::super::budget::SharedSizeBudget;
    use super::super::capture_policy::{
        CF_TEXT, CF_UNICODETEXT, ClipboardSource, CodePage, Descriptor, SizeState, TextDecoder,
    };
    use super::super::restore::ClipboardWrite;
    use super::*;

    const WAIT_LIMIT: Duration = Duration::from_secs(2);

    fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
        mutex
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    fn wait_on_clipboard(
        clipboard: &Arc<Mutex<ClipboardData>>,
        describe: &str,
        ready: impl Fn(&ClipboardData) -> bool,
    ) {
        let deadline = Instant::now() + WAIT_LIMIT;
        loop {
            if ready(&lock(clipboard)) {
                return;
            }
            if Instant::now() >= deadline {
                panic!("timed out waiting for {describe}");
            }
            thread::sleep(Duration::from_millis(1));
        }
    }

    struct Gate {
        open: Mutex<bool>,
        changed: Condvar,
    }

    impl Gate {
        fn closed() -> Arc<Self> {
            Arc::new(Self {
                open: Mutex::new(false),
                changed: Condvar::new(),
            })
        }

        fn open(&self) {
            *lock(&self.open) = true;
            self.changed.notify_all();
        }

        fn wait(&self) {
            let mut open = lock(&self.open);
            while !*open {
                open = self
                    .changed
                    .wait(open)
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
            }
        }
    }

    enum CreateOutcome {
        Success,
        StopHandlePanic,
        Failure(String),
        Panic,
    }

    enum FakeNext {
        Result(Result<MonitorSignal, String>),
        Panic,
        GatedError(Arc<Gate>),
    }

    #[derive(Default)]
    struct MonitorState {
        create_outcomes: VecDeque<CreateOutcome>,
        create_gates: VecDeque<Arc<Gate>>,
        events: VecDeque<FakeNext>,
        gated_error_waiting: bool,
        stopped: bool,
        port_create_calls: usize,
        create_thread: Option<ThreadId>,
        create_threads: Vec<ThreadId>,
        create_times: Vec<Instant>,
        stop_handle_thread: Option<ThreadId>,
        next_threads: Vec<ThreadId>,
        stop_calls: usize,
        monitor_drops: usize,
        monitor_exit_thread: Option<ThreadId>,
        port_drop_thread: Option<ThreadId>,
    }

    struct FakeMonitorShared {
        state: Mutex<MonitorState>,
        changed: Condvar,
    }

    impl FakeMonitorShared {
        fn new() -> Arc<Self> {
            Arc::new(Self {
                state: Mutex::new(MonitorState::default()),
                changed: Condvar::new(),
            })
        }

        fn update<R>(&self, change: impl FnOnce(&mut MonitorState) -> R) -> R {
            let result = change(&mut lock(&self.state));
            self.changed.notify_all();
            result
        }

        fn read<R>(&self, read: impl FnOnce(&MonitorState) -> R) -> R {
            read(&lock(&self.state))
        }

        fn wait_until<R>(&self, describe: &str, ready: impl Fn(&MonitorState) -> Option<R>) -> R {
            let deadline = Instant::now() + WAIT_LIMIT;
            let mut state = lock(&self.state);
            loop {
                if let Some(result) = ready(&state) {
                    return result;
                }
                let remaining = deadline.saturating_duration_since(Instant::now());
                if remaining.is_zero() {
                    panic!("timed out waiting for {describe}");
                }
                let (guard, _) = self
                    .changed
                    .wait_timeout(state, remaining)
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
                state = guard;
            }
        }

        fn script_change(&self) {
            self.update(|state| {
                state
                    .events
                    .push_back(FakeNext::Result(Ok(MonitorSignal::Changed)));
            });
        }

        fn script_error(&self, message: &str) {
            self.update(|state| {
                state
                    .events
                    .push_back(FakeNext::Result(Err(message.to_owned())));
            });
        }

        fn script_panic(&self) {
            self.update(|state| state.events.push_back(FakeNext::Panic));
        }

        fn script_gated_error(&self, gate: Arc<Gate>) {
            self.update(|state| state.events.push_back(FakeNext::GatedError(gate)));
        }

        fn fail_create(&self, message: &str) {
            self.update(|state| {
                state
                    .create_outcomes
                    .push_back(CreateOutcome::Failure(message.to_owned()));
            });
        }

        fn panic_create(&self) {
            self.update(|state| state.create_outcomes.push_back(CreateOutcome::Panic));
        }

        fn create_with_panicking_stop_handle(&self) {
            self.update(|state| {
                state
                    .create_outcomes
                    .push_back(CreateOutcome::StopHandlePanic);
            });
        }

        fn block_create(&self) -> Arc<Gate> {
            let gate = Gate::closed();
            self.update(|state| state.create_gates.push_back(Arc::clone(&gate)));
            gate
        }
    }

    struct FakeMonitorPort {
        shared: Arc<FakeMonitorShared>,
    }

    impl FakeMonitorPort {
        fn new(shared: Arc<FakeMonitorShared>) -> Self {
            Self { shared }
        }
    }

    impl ClipboardMonitorPort for FakeMonitorPort {
        type Monitor = FakeMonitor;

        fn create(&mut self) -> Result<FakeMonitor, String> {
            let (gate, outcome) = self.shared.update(|state| {
                state.port_create_calls += 1;
                let thread = thread::current().id();
                state.create_thread = Some(thread);
                state.create_threads.push(thread);
                state.create_times.push(Instant::now());
                (
                    state.create_gates.pop_front(),
                    state
                        .create_outcomes
                        .pop_front()
                        .unwrap_or(CreateOutcome::Success),
                )
            });
            if let Some(gate) = gate {
                gate.wait();
            }
            match outcome {
                CreateOutcome::Success => Ok(FakeMonitor {
                    shared: Arc::clone(&self.shared),
                    panic_stop_handle: false,
                }),
                CreateOutcome::StopHandlePanic => Ok(FakeMonitor {
                    shared: Arc::clone(&self.shared),
                    panic_stop_handle: true,
                }),
                CreateOutcome::Failure(message) => Err(message),
                CreateOutcome::Panic => panic!("injected monitor creation panic"),
            }
        }
    }

    impl Drop for FakeMonitorPort {
        fn drop(&mut self) {
            self.shared.update(|state| {
                state.port_drop_thread = Some(thread::current().id());
            });
        }
    }

    struct FakeMonitor {
        shared: Arc<FakeMonitorShared>,
        panic_stop_handle: bool,
    }

    impl Drop for FakeMonitor {
        fn drop(&mut self) {
            self.shared.update(|state| {
                state.monitor_drops += 1;
                state.monitor_exit_thread = Some(thread::current().id());
            });
        }
    }

    impl ClipboardMonitor for FakeMonitor {
        type Stop = FakeMonitorStop;

        fn stop_handle(&self) -> FakeMonitorStop {
            self.shared.update(|state| {
                state.stop_handle_thread = Some(thread::current().id());
            });
            if self.panic_stop_handle {
                panic!("injected monitor stop handle panic");
            }
            FakeMonitorStop {
                shared: Arc::clone(&self.shared),
            }
        }

        fn next(&mut self) -> Result<MonitorSignal, String> {
            let mut state = lock(&self.shared.state);
            state.next_threads.push(thread::current().id());
            self.shared.changed.notify_all();
            loop {
                if state.stopped {
                    return Ok(MonitorSignal::Stopped);
                }
                if let Some(event) = state.events.pop_front() {
                    match event {
                        FakeNext::Result(result) => return result,
                        FakeNext::Panic => {
                            drop(state);
                            panic!("injected monitor next panic");
                        }
                        FakeNext::GatedError(gate) => {
                            state.gated_error_waiting = true;
                            self.shared.changed.notify_all();
                            drop(state);
                            gate.wait();
                            return Err("monitor failed".to_owned());
                        }
                    }
                }
                state = self
                    .shared
                    .changed
                    .wait(state)
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
            }
        }
    }

    struct FakeMonitorStop {
        shared: Arc<FakeMonitorShared>,
    }

    impl MonitorStop for FakeMonitorStop {
        fn stop(self) {
            self.shared.update(|state| {
                state.stop_calls += 1;
                state.stopped = true;
            });
        }
    }

    #[derive(Default)]
    struct ClipboardData {
        formats: Vec<(u32, Option<Vec<u8>>)>,
        sequence: Sequence,
        read_open_fails: bool,
        open_gate: Option<Arc<Gate>>,
        write_open_gate: Option<Arc<Gate>>,
        write_open_fails: bool,
        empty_fails: bool,
        failing_sets: Vec<u32>,
        close_fails: bool,
        sequence_reads: usize,
        descriptor_reads: usize,
        observer_open_threads: Vec<ThreadId>,
        decoder_threads: Vec<ThreadId>,
        writer_threads: Vec<ThreadId>,
        owner_exit_thread: Option<ThreadId>,
    }

    struct FakeObserver {
        shared: Arc<Mutex<ClipboardData>>,
    }

    impl Drop for FakeObserver {
        fn drop(&mut self) {
            lock(&self.shared).owner_exit_thread = Some(thread::current().id());
        }
    }

    impl ClipboardObserver for FakeObserver {
        type Source = FakeSource;

        fn open(&mut self) -> Option<FakeSource> {
            let gate = {
                let mut data = lock(&self.shared);
                data.observer_open_threads.push(thread::current().id());
                data.open_gate.take()
            };
            if let Some(gate) = gate {
                gate.wait();
            }
            let data = lock(&self.shared);
            if data.read_open_fails {
                return None;
            }
            drop(data);
            Some(FakeSource {
                shared: Arc::clone(&self.shared),
            })
        }
    }

    struct FakeSource {
        shared: Arc<Mutex<ClipboardData>>,
    }

    impl ClipboardSource for FakeSource {
        fn descriptors(&mut self) -> Vec<Descriptor> {
            let mut data = lock(&self.shared);
            data.descriptor_reads += 1;
            data.formats
                .iter()
                .map(|(id, bytes)| Descriptor {
                    id: *id,
                    name: None,
                    size: match bytes {
                        None => SizeState::Unknown,
                        Some(bytes) if bytes.is_empty() => SizeState::Zero,
                        Some(bytes) => SizeState::Known(bytes.len() as u64),
                    },
                })
                .collect()
        }

        fn read(&mut self, descriptor: &Descriptor) -> Option<Arc<[u8]>> {
            let data = lock(&self.shared);
            data.formats
                .iter()
                .find(|(id, _)| *id == descriptor.id)
                .and_then(|(_, bytes)| bytes.as_ref())
                .map(|bytes| Arc::from(bytes.as_slice()))
        }

        fn sequence(&mut self) -> Option<u32> {
            let mut data = lock(&self.shared);
            data.sequence_reads += 1;
            data.sequence
        }
    }

    struct FakeDecoder {
        shared: Arc<Mutex<ClipboardData>>,
    }

    impl TextDecoder for FakeDecoder {
        fn decode(&self, bytes: &[u8], _code_page: CodePage) -> String {
            lock(&self.shared)
                .decoder_threads
                .push(thread::current().id());
            bytes.iter().map(|&byte| char::from(byte)).collect()
        }

        fn decoded_len(&self, bytes: &[u8], _code_page: CodePage) -> usize {
            bytes.iter().map(|&byte| char::from(byte).len_utf8()).sum()
        }
    }

    struct FakeWriter {
        shared: Arc<Mutex<ClipboardData>>,
    }

    impl ClipboardWrite for FakeWriter {
        fn open(&mut self) -> bool {
            let gate = {
                let mut data = lock(&self.shared);
                data.writer_threads.push(thread::current().id());
                data.write_open_gate.take()
            };
            if let Some(gate) = gate {
                gate.wait();
            }
            !lock(&self.shared).write_open_fails
        }

        fn empty(&mut self) -> bool {
            let mut data = lock(&self.shared);
            data.writer_threads.push(thread::current().id());
            !data.empty_fails
        }

        fn set(&mut self, format_id: u32, _bytes: &[u8]) -> bool {
            let mut data = lock(&self.shared);
            data.writer_threads.push(thread::current().id());
            !data.failing_sets.contains(&format_id)
        }

        fn sequence(&mut self) -> Option<u32> {
            let mut data = lock(&self.shared);
            data.writer_threads.push(thread::current().id());
            data.sequence
        }

        fn close(&mut self) -> bool {
            let mut data = lock(&self.shared);
            data.writer_threads.push(thread::current().id());
            !data.close_fails
        }
    }

    type FakeAdapter = ClipboardAdapter<FakeMonitorPort>;

    fn fake_ports(
        clipboard: &Arc<Mutex<ClipboardData>>,
    ) -> OwnerPorts<FakeObserver, FakeDecoder, FakeWriter> {
        OwnerPorts::new(
            FakeObserver {
                shared: Arc::clone(clipboard),
            },
            FakeDecoder {
                shared: Arc::clone(clipboard),
            },
            FakeWriter {
                shared: Arc::clone(clipboard),
            },
        )
    }

    struct FakeHarness {
        adapter: FakeAdapter,
        monitor: Arc<FakeMonitorShared>,
        clipboard: Arc<Mutex<ClipboardData>>,
        wakes: Receiver<()>,
        wake_control: WakeControl,
    }

    impl FakeHarness {
        fn await_wake(&self) {
            self.wakes
                .recv_timeout(WAIT_LIMIT)
                .expect("the UI is woken");
        }
    }

    #[derive(Clone, Default)]
    struct WakeControl {
        panic_next: Arc<AtomicBool>,
    }

    impl WakeControl {
        fn panic_next(&self) {
            self.panic_next.store(true, Ordering::SeqCst);
        }

        fn maybe_panic(&self) {
            if self.panic_next.swap(false, Ordering::SeqCst) {
                panic!("injected clipboard wake panic");
            }
        }
    }

    fn wake_channel() -> (WakeSignal, Receiver<()>, WakeControl) {
        let (sender, receiver) = mpsc::channel();
        let control = WakeControl::default();
        let wake_control = control.clone();
        let wake: WakeSignal = Arc::new(move || {
            wake_control.maybe_panic();
            let _ = sender.send(());
        });
        (wake, receiver, control)
    }

    fn budget() -> SharedSizeBudget {
        SharedSizeBudget::new(SizeBudget::new(1024))
    }

    fn timings_with_backoff(initial: Duration, max: Duration) -> Timings {
        Timings {
            monitor_initial_backoff: initial,
            monitor_max_backoff: max,
            ..Timings::default()
        }
    }

    fn timings_with_read_retry(delays: [Duration; 3]) -> Timings {
        Timings {
            read_retry_delays: delays,
            ..Timings::default()
        }
    }

    fn start_fake_with(timings: Timings) -> FakeHarness {
        start_fake_with_sequence(timings, None)
    }

    fn start_fake_with_sequence(timings: Timings, initial_sequence: Sequence) -> FakeHarness {
        let monitor = FakeMonitorShared::new();
        let clipboard = Arc::new(Mutex::new(ClipboardData::default()));
        let (wake, wakes, wake_control) = wake_channel();
        let adapter = FakeAdapter::start_with(
            ClipboardStart {
                wake,
                budget: budget(),
                timings,
                initial_sequence,
            },
            FakeMonitorPort::new(Arc::clone(&monitor)),
            fake_ports(&clipboard),
        )
        .expect("the clipboard threads start");
        FakeHarness {
            adapter,
            monitor,
            clipboard,
            wakes,
            wake_control,
        }
    }

    fn start_fake() -> FakeHarness {
        start_fake_with(Timings::default())
    }

    fn start_result(
        monitor: &Arc<FakeMonitorShared>,
        clipboard: &Arc<Mutex<ClipboardData>>,
        timings: Timings,
    ) -> Result<FakeAdapter, ShellError> {
        let (wake, _wakes, _) = wake_channel();
        FakeAdapter::start_with(
            ClipboardStart {
                wake,
                budget: budget(),
                timings,
                initial_sequence: None,
            },
            FakeMonitorPort::new(Arc::clone(monitor)),
            fake_ports(clipboard),
        )
    }

    #[test]
    fn startup_creates_the_monitor_and_waits_on_one_non_test_thread() {
        let harness = start_fake();
        let monitor_thread = harness
            .monitor
            .wait_until("the monitor to wait for a notification", |state| {
                state.next_threads.first().copied()
            });
        let test_thread = thread::current().id();
        assert_ne!(monitor_thread, test_thread);
        let (create_calls, create_thread, stop_handle_thread, next_threads) =
            harness.monitor.read(|state| {
                (
                    state.port_create_calls,
                    state.create_thread,
                    state.stop_handle_thread,
                    state.next_threads.clone(),
                )
            });
        assert_eq!(create_calls, 1);
        assert_eq!(create_thread, Some(monitor_thread));
        assert_eq!(stop_handle_thread, Some(monitor_thread));
        assert!(next_threads.iter().all(|id| *id == monitor_thread));
        drop(harness.adapter);
    }

    #[test]
    fn a_scripted_monitor_change_delivers_one_capture_from_the_owner_thread() {
        let mut harness = start_fake();
        {
            let mut data = lock(&harness.clipboard);
            data.formats = vec![(CF_TEXT, Some(b"hello".to_vec()))];
            data.sequence = Some(1);
        }
        harness.monitor.script_change();
        harness.await_wake();

        let capture = harness.adapter.try_take_capture().expect("one capture");
        assert_eq!(capture.display_text(), "hello");
        assert_eq!(harness.adapter.try_take_capture(), None);
        assert!(harness.wakes.try_recv().is_err());

        let test_thread = thread::current().id();
        let data = lock(&harness.clipboard);
        assert!(!data.observer_open_threads.is_empty());
        assert!(
            data.observer_open_threads
                .iter()
                .all(|id| *id != test_thread)
        );
        let owner_thread = data.observer_open_threads[0];
        assert!(
            data.observer_open_threads
                .iter()
                .all(|id| *id == owner_thread)
        );
        assert!(!data.decoder_threads.is_empty());
        assert!(data.decoder_threads.iter().all(|id| *id == owner_thread));
    }

    #[test]
    fn a_queued_write_yields_one_accepted_outcome_and_wake() {
        let mut harness = start_fake();
        harness
            .adapter
            .write(CapturedContent::text("restored"))
            .expect("the owner is alive");
        harness.await_wake();

        assert_eq!(
            harness.adapter.try_take_restore_outcome(),
            Some(RestoreOutcome::Accepted)
        );
        assert_eq!(harness.adapter.try_take_restore_outcome(), None);
        assert!(harness.wakes.try_recv().is_err());

        let test_thread = thread::current().id();
        let data = lock(&harness.clipboard);
        assert!(!data.writer_threads.is_empty());
        let owner_thread = data.writer_threads[0];
        assert_ne!(owner_thread, test_thread);
        assert!(data.writer_threads.iter().all(|id| *id == owner_thread));
    }

    #[test]
    fn stopping_the_adapter_signals_both_threads_and_joins_them_before_drop_returns() {
        let mut harness = start_fake();
        harness
            .adapter
            .write(CapturedContent::text("restored"))
            .expect("the owner is alive");
        harness.await_wake();
        assert_eq!(
            harness.adapter.try_take_restore_outcome(),
            Some(RestoreOutcome::Accepted)
        );
        let monitor_thread = harness
            .monitor
            .wait_until("the monitor to wait for a notification", |state| {
                state.next_threads.first().copied()
            });
        let owner_thread = lock(&harness.clipboard).writer_threads[0];

        drop(harness.adapter);

        let (stop_calls, stopped, monitor_exit_thread) = harness
            .monitor
            .read(|state| (state.stop_calls, state.stopped, state.monitor_exit_thread));
        assert_eq!(stop_calls, 1, "the monitor stop handle is consumed once");
        assert!(stopped, "stopping ends the monitor wait");
        assert_eq!(monitor_exit_thread, Some(monitor_thread));
        assert_eq!(
            lock(&harness.clipboard).owner_exit_thread,
            Some(owner_thread)
        );
    }

    #[test]
    fn a_monitor_creation_failure_returns_its_error_and_joins_the_failed_thread() {
        let monitor = FakeMonitorShared::new();
        monitor.fail_create("monitor unavailable");
        let clipboard = Arc::new(Mutex::new(ClipboardData::default()));

        let result = start_result(&monitor, &clipboard, Timings::default());

        assert_eq!(
            result.err(),
            Some(ShellError::Monitor("monitor unavailable".to_owned()))
        );
        let (create_thread, port_drop_thread, monitor_exit_thread, stop_calls, stop_handle_thread) =
            monitor.read(|state| {
                (
                    state.create_thread,
                    state.port_drop_thread,
                    state.monitor_exit_thread,
                    state.stop_calls,
                    state.stop_handle_thread,
                )
            });
        let monitor_thread = create_thread.expect("the monitor thread called create");
        assert_ne!(monitor_thread, thread::current().id());
        assert_eq!(
            port_drop_thread,
            Some(monitor_thread),
            "the failed monitor thread was joined before return"
        );
        assert_eq!(monitor_exit_thread, None);
        assert_eq!(stop_calls, 0);
        assert_eq!(stop_handle_thread, None);
        let data = lock(&clipboard);
        assert!(data.writer_threads.is_empty(), "the owner never starts");
        assert!(data.observer_open_threads.is_empty());
    }

    #[test]
    fn a_monitor_creation_timeout_returns_startup_timed_out_and_does_not_start_the_owner() {
        let monitor = FakeMonitorShared::new();
        let gate = monitor.block_create();
        let clipboard = Arc::new(Mutex::new(ClipboardData::default()));
        let timings = Timings {
            start_timeout: Duration::from_millis(20),
            ..Timings::default()
        };

        let result = start_result(&monitor, &clipboard, timings);

        assert_eq!(
            result.err(),
            Some(ShellError::Monitor("startup timed out".to_owned()))
        );
        let monitor_thread = monitor.wait_until("the monitor thread to block in create", |state| {
            state.create_thread
        });
        assert_eq!(monitor.read(|state| state.port_create_calls), 1);
        assert_ne!(monitor_thread, thread::current().id());
        assert_eq!(monitor.read(|state| state.stop_calls), 0);
        assert_eq!(monitor.read(|state| state.monitor_exit_thread), None);
        assert_eq!(monitor.read(|state| state.port_drop_thread), None);
        {
            let data = lock(&clipboard);
            assert!(data.writer_threads.is_empty(), "the owner never starts");
            assert!(data.observer_open_threads.is_empty());
        }

        gate.open();
        monitor.wait_until("the timed-out monitor thread to finish", |state| {
            (state.monitor_exit_thread.is_some() && state.port_drop_thread.is_some()).then_some(())
        });
        let (monitor_exit_thread, port_drop_thread, stop_calls, stop_handle_thread) =
            monitor.read(|state| {
                (
                    state.monitor_exit_thread,
                    state.port_drop_thread,
                    state.stop_calls,
                    state.stop_handle_thread,
                )
            });
        assert_eq!(monitor_exit_thread, Some(monitor_thread));
        assert_eq!(port_drop_thread, Some(monitor_thread));
        assert_eq!(stop_handle_thread, Some(monitor_thread));
        assert_eq!(stop_calls, 0, "the stop handle never reached the caller");
    }

    #[test]
    fn an_owner_reported_startup_error_stops_the_monitor_and_joins_the_owner() {
        let monitor = FakeMonitorShared::new();
        let (finished_tx, finished) = mpsc::channel();
        let result = FakeAdapter::start_with_owner_body(
            Timings::default(),
            FakeMonitorPort::new(Arc::clone(&monitor)),
            move |thread| {
                let OwnerThread { ready, .. } = thread;
                let _ = ready.send(Err("owner unavailable".to_owned()));
                let _ = finished_tx.send(());
            },
        );

        assert_eq!(
            result.err(),
            Some(ShellError::Write("owner unavailable".to_owned()))
        );
        finished
            .recv_timeout(WAIT_LIMIT)
            .expect("the owner thread ended before start returned");
        let monitor_thread = monitor
            .read(|state| state.create_thread)
            .expect("the monitor thread created a monitor");
        let (stop_calls, monitor_exit_thread, port_drop_thread) = monitor.read(|state| {
            (
                state.stop_calls,
                state.monitor_exit_thread,
                state.port_drop_thread,
            )
        });
        assert_eq!(stop_calls, 1);
        assert_eq!(monitor_exit_thread, Some(monitor_thread));
        assert_eq!(port_drop_thread, Some(monitor_thread));
    }

    #[test]
    fn an_owner_startup_timeout_returns_startup_timed_out_without_waiting_for_the_blocked_owner() {
        let monitor = FakeMonitorShared::new();
        let runner_monitor = Arc::clone(&monitor);
        let gate = Gate::closed();
        let owner_gate = Arc::clone(&gate);
        let (started_tx, started) = mpsc::channel();
        let (finished_tx, finished) = mpsc::channel();
        let (result_tx, result_rx) = mpsc::channel();
        let timings = Timings {
            start_timeout: Duration::from_millis(20),
            ..Timings::default()
        };

        let runner = thread::spawn(move || {
            let result = FakeAdapter::start_with_owner_body(
                timings,
                FakeMonitorPort::new(runner_monitor),
                move |thread| {
                    let OwnerThread { ready, .. } = thread;
                    let _ = started_tx.send(());
                    owner_gate.wait();
                    let _ = ready.send(Ok(()));
                    let _ = finished_tx.send(());
                },
            );
            let _ = result_tx.send(result.map(|_| ()));
        });

        started
            .recv_timeout(WAIT_LIMIT)
            .expect("the owner thread started");
        let result = result_rx
            .recv_timeout(WAIT_LIMIT)
            .expect("start returned without waiting for the blocked owner");
        assert_eq!(
            result,
            Err(ShellError::Write("startup timed out".to_owned()))
        );
        assert!(
            finished.try_recv().is_err(),
            "the blocked owner is still running"
        );
        let monitor_thread = monitor
            .read(|state| state.create_thread)
            .expect("the monitor thread created a monitor");
        let (stop_calls, monitor_exit_thread, port_drop_thread) = monitor.read(|state| {
            (
                state.stop_calls,
                state.monitor_exit_thread,
                state.port_drop_thread,
            )
        });
        assert_eq!(stop_calls, 1);
        assert_eq!(monitor_exit_thread, Some(monitor_thread));
        assert_eq!(port_drop_thread, Some(monitor_thread));

        gate.open();
        finished
            .recv_timeout(WAIT_LIMIT)
            .expect("the released owner thread ended");
        runner.join().expect("the start runner finishes");
    }

    #[test]
    fn an_owner_that_exits_without_reporting_returns_startup_thread_exited() {
        let monitor = FakeMonitorShared::new();
        let (finished_tx, finished) = mpsc::channel();
        let result = FakeAdapter::start_with_owner_body(
            Timings::default(),
            FakeMonitorPort::new(Arc::clone(&monitor)),
            move |thread| {
                drop(thread);
                let _ = finished_tx.send(());
            },
        );

        assert_eq!(
            result.err(),
            Some(ShellError::Write("startup thread exited".to_owned()))
        );
        finished
            .recv_timeout(WAIT_LIMIT)
            .expect("the owner thread ran");
        let monitor_thread = monitor
            .read(|state| state.create_thread)
            .expect("the monitor thread created a monitor");
        let (stop_calls, monitor_exit_thread, port_drop_thread) = monitor.read(|state| {
            (
                state.stop_calls,
                state.monitor_exit_thread,
                state.port_drop_thread,
            )
        });
        assert_eq!(stop_calls, 1);
        assert_eq!(monitor_exit_thread, Some(monitor_thread));
        assert_eq!(port_drop_thread, Some(monitor_thread));
    }

    #[test]
    fn a_disconnected_monitor_readiness_channel_maps_to_monitor() {
        let (sender, receiver) = mpsc::sync_channel::<Result<(), String>>(1);
        drop(sender);

        assert_eq!(
            await_ready(
                &receiver,
                Timings::default().start_timeout,
                ShellError::Monitor
            ),
            StartupReport::Exited(ShellError::Monitor("startup thread exited".to_owned()))
        );
    }

    #[test]
    fn a_disconnected_write_readiness_channel_maps_to_write() {
        let (sender, receiver) = mpsc::sync_channel::<Result<(), String>>(1);
        drop(sender);

        assert_eq!(
            await_ready(
                &receiver,
                Timings::default().start_timeout,
                ShellError::Write
            ),
            StartupReport::Exited(ShellError::Write("startup thread exited".to_owned()))
        );
    }

    #[test]
    fn a_ready_report_passes_through() {
        let (sender, receiver) = mpsc::sync_channel::<Result<(), String>>(1);
        sender.send(Ok(())).unwrap();

        assert_eq!(
            await_ready(
                &receiver,
                Timings::default().start_timeout,
                ShellError::Write
            ),
            StartupReport::Ready(Ok(()))
        );
    }

    #[test]
    fn a_reported_thread_error_passes_through() {
        let (sender, receiver) = mpsc::sync_channel::<Result<(), String>>(1);
        sender.send(Err("monitor unavailable".to_owned())).unwrap();

        assert_eq!(
            await_ready(
                &receiver,
                Timings::default().start_timeout,
                ShellError::Monitor
            ),
            StartupReport::Ready(Err("monitor unavailable".to_owned()))
        );
    }

    #[test]
    fn a_timed_out_monitor_readiness_channel_maps_to_monitor() {
        let (_sender, receiver) = mpsc::sync_channel::<Result<(), String>>(1);

        assert_eq!(
            await_ready(&receiver, Duration::from_millis(10), ShellError::Monitor),
            StartupReport::TimedOut(ShellError::Monitor("startup timed out".to_owned()))
        );
    }

    #[test]
    fn a_timed_out_write_readiness_channel_maps_to_write() {
        let (_sender, receiver) = mpsc::sync_channel::<Result<(), String>>(1);

        assert_eq!(
            await_ready(&receiver, Duration::from_millis(10), ShellError::Write),
            StartupReport::TimedOut(ShellError::Write("startup timed out".to_owned()))
        );
    }

    #[derive(Clone, Debug)]
    struct RecordedEvent {
        message: String,
        fields: Vec<(String, String)>,
    }

    struct RecordingSubscriber {
        events: Arc<Mutex<Vec<RecordedEvent>>>,
    }

    impl RecordingSubscriber {
        fn new() -> (Self, Arc<Mutex<Vec<RecordedEvent>>>) {
            let events = Arc::new(Mutex::new(Vec::new()));
            (
                Self {
                    events: Arc::clone(&events),
                },
                events,
            )
        }
    }

    impl tracing::Subscriber for RecordingSubscriber {
        fn enabled(&self, _metadata: &tracing::Metadata<'_>) -> bool {
            true
        }

        fn new_span(&self, _span: &tracing::span::Attributes<'_>) -> tracing::span::Id {
            tracing::span::Id::from_u64(1)
        }

        fn record(&self, _span: &tracing::span::Id, _values: &tracing::span::Record<'_>) {}

        fn record_follows_from(&self, _span: &tracing::span::Id, _follows: &tracing::span::Id) {}

        fn event(&self, event: &tracing::Event<'_>) {
            struct EventVisitor {
                message: String,
                fields: Vec<(String, String)>,
            }

            impl EventVisitor {
                fn record_field(&mut self, field: &tracing::field::Field, value: String) {
                    if field.name() == "message" {
                        self.message = value;
                    } else {
                        self.fields.push((field.name().to_owned(), value));
                    }
                }
            }

            impl tracing::field::Visit for EventVisitor {
                fn record_debug(
                    &mut self,
                    field: &tracing::field::Field,
                    value: &dyn std::fmt::Debug,
                ) {
                    self.record_field(field, format!("{value:?}"));
                }

                fn record_str(&mut self, field: &tracing::field::Field, value: &str) {
                    self.record_field(field, value.to_owned());
                }

                fn record_u64(&mut self, field: &tracing::field::Field, value: u64) {
                    self.record_field(field, value.to_string());
                }

                fn record_i64(&mut self, field: &tracing::field::Field, value: i64) {
                    self.record_field(field, value.to_string());
                }
            }

            let mut visitor = EventVisitor {
                message: String::new(),
                fields: Vec::new(),
            };
            event.record(&mut visitor);
            lock(&self.events).push(RecordedEvent {
                message: visitor.message,
                fields: visitor.fields,
            });
        }

        fn enter(&self, _span: &tracing::span::Id) {}

        fn exit(&self, _span: &tracing::span::Id) {}
    }

    fn start_logged(
        clipboard: Arc<Mutex<ClipboardData>>,
    ) -> (FakeAdapter, Receiver<()>, Arc<Mutex<Vec<RecordedEvent>>>) {
        let (harness, recorded) = start_logged_with(clipboard, Timings::default(), None);
        (harness.adapter, harness.wakes, recorded)
    }

    fn start_logged_with(
        clipboard: Arc<Mutex<ClipboardData>>,
        timings: Timings,
        initial_sequence: Sequence,
    ) -> (FakeHarness, Arc<Mutex<Vec<RecordedEvent>>>) {
        let monitor = FakeMonitorShared::new();
        let (wake, wakes, wake_control) = wake_channel();
        let (subscriber, recorded) = RecordingSubscriber::new();
        let adapter = tracing::subscriber::with_default(subscriber, || {
            FakeAdapter::start_with(
                ClipboardStart {
                    wake,
                    budget: budget(),
                    timings,
                    initial_sequence,
                },
                FakeMonitorPort::new(Arc::clone(&monitor)),
                fake_ports(&clipboard),
            )
            .expect("the clipboard threads start")
        });
        let harness = FakeHarness {
            adapter,
            monitor,
            clipboard,
            wakes,
            wake_control,
        };
        (harness, recorded)
    }

    #[test]
    fn a_monitor_error_logs_one_loss_and_recreates_the_monitor_on_the_same_thread() {
        let clipboard = Arc::new(Mutex::new(ClipboardData::default()));
        let (mut harness, recorded) = start_logged_with(
            Arc::clone(&clipboard),
            timings_with_backoff(Duration::from_millis(2), Duration::from_millis(4)),
            None,
        );
        let monitor_thread = harness.monitor.wait_until("the monitor to wait", |state| {
            state.create_threads.first().copied()
        });
        harness.monitor.script_error("monitor failed");
        harness
            .monitor
            .wait_until("the replacement monitor to wait", |state| {
                (state.create_threads.len() == 2 && state.next_threads.len() >= 2).then_some(())
            });

        let (create_threads, next_threads, monitor_drops, monitor_exit_thread, stop_calls) =
            harness.monitor.read(|state| {
                (
                    state.create_threads.clone(),
                    state.next_threads.clone(),
                    state.monitor_drops,
                    state.monitor_exit_thread,
                    state.stop_calls,
                )
            });
        assert_eq!(create_threads, vec![monitor_thread, monitor_thread]);
        assert!(
            next_threads.iter().all(|id| *id == monitor_thread),
            "every monitor wait ran on the monitor thread"
        );
        assert_eq!(monitor_drops, 1, "the lost monitor was destroyed");
        assert_eq!(monitor_exit_thread, Some(monitor_thread));
        assert_eq!(stop_calls, 0, "the stale lost-monitor handle was cleared");
        let events = lock(&recorded);
        assert_eq!(events.len(), 1, "one loss logs once");
        assert_eq!(events[0].message, "clipboard monitor lost");
        assert!(events[0].fields.is_empty());
        drop(events);

        {
            let mut data = lock(&harness.clipboard);
            data.formats = vec![(CF_TEXT, Some(b"after loss".to_vec()))];
            data.sequence = Some(1);
        }
        harness.monitor.script_change();
        harness.await_wake();
        let capture = harness.adapter.try_take_capture().expect("one capture");
        assert_eq!(capture.display_text(), "after loss");
        drop(harness.adapter);
    }

    #[test]
    fn a_monitor_panic_logs_one_loss_and_recreates_without_clipboard_content() {
        let clipboard = Arc::new(Mutex::new(ClipboardData::default()));
        {
            let mut data = lock(&clipboard);
            data.formats = vec![(CF_TEXT, Some(b"secret".to_vec()))];
            data.sequence = Some(1);
        }
        let (mut harness, recorded) = start_logged_with(
            Arc::clone(&clipboard),
            timings_with_backoff(Duration::from_millis(2), Duration::from_millis(4)),
            Some(1),
        );
        let monitor_thread = harness.monitor.wait_until("the monitor to wait", |state| {
            state.create_threads.first().copied()
        });
        harness.monitor.script_panic();
        harness
            .monitor
            .wait_until("the replacement monitor to wait", |state| {
                (state.create_threads.len() == 2 && state.next_threads.len() >= 2).then_some(())
            });

        let (create_threads, monitor_drops, monitor_exit_thread) = harness.monitor.read(|state| {
            (
                state.create_threads.clone(),
                state.monitor_drops,
                state.monitor_exit_thread,
            )
        });
        assert_eq!(create_threads, vec![monitor_thread, monitor_thread]);
        assert_eq!(monitor_drops, 1);
        assert_eq!(monitor_exit_thread, Some(monitor_thread));
        let events = lock(&recorded);
        assert_eq!(events.len(), 1, "one panic logs one loss");
        assert_eq!(events[0].message, "clipboard monitor lost");
        assert!(events[0].fields.is_empty());
        assert!(!events[0].message.contains("secret"));
        drop(events);

        {
            let mut data = lock(&harness.clipboard);
            data.formats = vec![(CF_TEXT, Some(b"after panic".to_vec()))];
            data.sequence = Some(2);
        }
        harness.monitor.script_change();
        harness.await_wake();
        let capture = harness.adapter.try_take_capture().expect("one capture");
        assert_eq!(capture.display_text(), "after panic");
        drop(harness.adapter);
    }

    #[test]
    fn failed_recovery_attempts_are_quiet_and_have_no_attempt_limit() {
        let clipboard = Arc::new(Mutex::new(ClipboardData::default()));
        let (mut harness, recorded) = start_logged_with(
            Arc::clone(&clipboard),
            timings_with_backoff(Duration::from_millis(1), Duration::from_millis(2)),
            None,
        );
        let monitor_thread = harness.monitor.wait_until("the monitor to wait", |state| {
            state.create_threads.first().copied()
        });
        for _ in 0..8 {
            harness.monitor.fail_create("busy");
        }
        harness.monitor.panic_create();
        harness.monitor.fail_create("busy");
        harness.monitor.script_error("monitor failed");
        harness
            .monitor
            .wait_until("the successful replacement monitor", |state| {
                (state.create_threads.len() == 12 && state.next_threads.len() >= 2).then_some(())
            });

        let (create_threads, monitor_drops, monitor_exit_thread) = harness.monitor.read(|state| {
            (
                state.create_threads.clone(),
                state.monitor_drops,
                state.monitor_exit_thread,
            )
        });
        assert_eq!(create_threads.len(), 12);
        assert!(
            create_threads.iter().all(|id| *id == monitor_thread),
            "every attempt ran on the monitor thread"
        );
        assert_eq!(monitor_drops, 1);
        assert_eq!(monitor_exit_thread, Some(monitor_thread));
        let events = lock(&recorded);
        assert_eq!(
            events.len(),
            1,
            "only the loss is logged, not the failed attempts"
        );
        assert_eq!(events[0].message, "clipboard monitor lost");
        assert!(events[0].fields.is_empty());
        drop(events);

        {
            let mut data = lock(&harness.clipboard);
            data.formats = vec![(CF_TEXT, Some(b"finally".to_vec()))];
            data.sequence = Some(1);
        }
        harness.monitor.script_change();
        harness.await_wake();
        let capture = harness.adapter.try_take_capture().expect("one capture");
        assert_eq!(capture.display_text(), "finally");
        drop(harness.adapter);
    }

    #[test]
    fn the_recovery_backoff_doubles_from_the_initial_delay_to_the_cap() {
        let timings = Timings::default();
        let mut backoff =
            Backoff::new(timings.monitor_initial_backoff, timings.monitor_max_backoff);
        let mut delays = Vec::new();
        for _ in 0..10 {
            delays.push(backoff.next());
        }

        assert_eq!(
            delays,
            vec![
                Duration::from_millis(100),
                Duration::from_millis(200),
                Duration::from_millis(400),
                Duration::from_millis(800),
                Duration::from_millis(1600),
                Duration::from_millis(3200),
                Duration::from_millis(6400),
                Duration::from_millis(12800),
                Duration::from_millis(25600),
                Duration::from_secs(30),
            ]
        );

        backoff.reset();
        assert_eq!(backoff.next(), Duration::from_millis(100));
    }

    #[test]
    fn the_recovery_backoff_grows_until_a_replacement_delivers_a_notification() {
        let initial = Duration::from_millis(20);
        let max = Duration::from_millis(200);
        let clipboard = Arc::new(Mutex::new(ClipboardData::default()));
        let (harness, recorded) = start_logged_with(
            Arc::clone(&clipboard),
            timings_with_backoff(initial, max),
            None,
        );
        harness.monitor.wait_until("the monitor to wait", |state| {
            state.next_threads.first().map(|_| ())
        });
        harness.monitor.script_error("first loss");
        harness.monitor.script_error("immediate second loss");
        harness
            .monitor
            .wait_until("the replacement after two losses", |state| {
                (state.create_threads.len() == 3 && state.next_threads.len() >= 3).then_some(())
            });
        harness.monitor.script_change();
        harness
            .monitor
            .wait_until("the reset monitor to wait again", |state| {
                (state.next_threads.len() >= 4).then_some(())
            });
        harness.monitor.script_error("third loss");
        harness
            .monitor
            .wait_until("the final replacement", |state| {
                (state.create_threads.len() == 4 && state.next_threads.len() >= 5).then_some(())
            });

        let times = harness.monitor.read(|state| state.create_times.clone());
        let first_gap = times[1] - times[0];
        let second_gap = times[2] - times[1];
        let reset_gap = times[3] - times[2];
        assert!(
            first_gap >= initial,
            "the first recovery waited the initial delay: {first_gap:?}"
        );
        assert!(
            second_gap >= initial * 2,
            "an immediately failing replacement kept growing the delay: {second_gap:?}"
        );
        assert!(
            reset_gap >= initial,
            "the delay reset to the initial wait after a notification: {reset_gap:?}"
        );
        assert!(
            reset_gap < max,
            "the delay reset instead of staying at the cap: {reset_gap:?}"
        );
        let events = lock(&recorded);
        assert_eq!(events.len(), 3, "each of the three losses logs once");
        for event in events.iter() {
            assert_eq!(event.message, "clipboard monitor lost");
            assert!(event.fields.is_empty());
        }
        drop(events);
        drop(harness.adapter);
    }

    #[test]
    fn failed_recovery_attempts_wait_growing_backoff_and_survive_stop_handle_panics() {
        let initial = Duration::from_millis(10);
        let max = Duration::from_millis(40);
        let clipboard = Arc::new(Mutex::new(ClipboardData::default()));
        let (harness, recorded) = start_logged_with(
            Arc::clone(&clipboard),
            timings_with_backoff(initial, max),
            None,
        );
        harness.monitor.wait_until("the monitor to wait", |state| {
            state.next_threads.first().map(|_| ())
        });
        let monitor_thread = harness.monitor.read(|state| state.create_threads[0]);
        harness.monitor.fail_create("busy");
        harness.monitor.panic_create();
        harness.monitor.create_with_panicking_stop_handle();
        harness.monitor.fail_create("busy");
        harness.monitor.script_error("monitor failed");
        harness
            .monitor
            .wait_until("the successful replacement monitor", |state| {
                (state.create_threads.len() == 6 && state.next_threads.len() >= 2).then_some(())
            });

        let (create_threads, create_times, monitor_drops, next_threads, stop_calls) =
            harness.monitor.read(|state| {
                (
                    state.create_threads.clone(),
                    state.create_times.clone(),
                    state.monitor_drops,
                    state.next_threads.clone(),
                    state.stop_calls,
                )
            });
        assert_eq!(create_threads.len(), 6);
        assert!(
            create_threads.iter().all(|id| *id == monitor_thread),
            "every attempt ran on the monitor thread"
        );
        let gaps: Vec<Duration> = create_times
            .windows(2)
            .map(|pair| pair[1] - pair[0])
            .collect();
        let minimums = [initial, initial * 2, initial * 4, initial * 4, initial * 4];
        assert_eq!(gaps.len(), minimums.len());
        for (gap, minimum) in gaps.iter().zip(minimums) {
            assert!(
                *gap >= minimum,
                "a failed attempt waited at least {minimum:?}: {gap:?}"
            );
        }
        assert_eq!(
            monitor_drops, 2,
            "the lost monitor and the panicking stop handle's monitor were dropped"
        );
        assert_eq!(
            stop_calls, 0,
            "the panicking stop handle never reached shutdown"
        );
        assert_eq!(
            next_threads.len(),
            2,
            "only the original and successful replacement entered next"
        );
        let events = lock(&recorded);
        assert_eq!(
            events.len(),
            1,
            "only the loss is logged, not the failed attempts"
        );
        assert_eq!(events[0].message, "clipboard monitor lost");
        assert!(events[0].fields.is_empty());
        drop(events);
        drop(harness.adapter);
    }

    #[test]
    fn a_monitor_error_while_stopping_does_not_log_a_loss_or_recreate() {
        let clipboard = Arc::new(Mutex::new(ClipboardData::default()));
        let (harness, recorded) = start_logged_with(
            Arc::clone(&clipboard),
            timings_with_backoff(Duration::from_millis(5), Duration::from_millis(10)),
            None,
        );
        let gate = Gate::closed();
        harness.monitor.script_gated_error(Arc::clone(&gate));
        harness
            .monitor
            .wait_until("the monitor error to block", |state| {
                state.gated_error_waiting.then_some(())
            });

        let FakeHarness {
            adapter, monitor, ..
        } = harness;
        let (done_tx, done_rx) = mpsc::channel();
        let dropper = thread::spawn(move || {
            drop(adapter);
            let _ = done_tx.send(());
        });
        monitor.wait_until("shutdown to stop the monitor", |state| {
            state.stopped.then_some(())
        });
        gate.open();
        done_rx
            .recv_timeout(WAIT_LIMIT)
            .expect("drop finishes after the blocked error returns");
        dropper.join().expect("the dropping thread finishes");

        let (create_calls, stop_calls, monitor_drops) = monitor.read(|state| {
            (
                state.port_create_calls,
                state.stop_calls,
                state.monitor_drops,
            )
        });
        assert_eq!(create_calls, 1, "stopping suppresses recreation");
        assert_eq!(stop_calls, 1);
        assert_eq!(monitor_drops, 1);
        assert!(
            lock(&recorded).is_empty(),
            "a loss after shutdown began is not logged"
        );
    }

    #[test]
    fn a_recreation_raises_the_pending_change_and_captures_a_new_sequence() {
        let mut harness = start_fake_with(timings_with_backoff(
            Duration::from_millis(5),
            Duration::from_millis(10),
        ));
        {
            let mut data = lock(&harness.clipboard);
            data.formats = vec![(CF_TEXT, Some(b"before".to_vec()))];
            data.sequence = Some(1);
        }
        harness.monitor.script_change();
        harness.await_wake();
        let capture = harness.adapter.try_take_capture().expect("one capture");
        assert_eq!(capture.display_text(), "before");
        harness
            .monitor
            .wait_until("the monitor to wait again", |state| {
                (state.next_threads.len() >= 2).then_some(())
            });

        {
            let mut data = lock(&harness.clipboard);
            data.formats = vec![(CF_TEXT, Some(b"missed".to_vec()))];
            data.sequence = Some(2);
        }
        harness.monitor.script_error("monitor failed");
        harness.await_wake();
        let capture = harness.adapter.try_take_capture().expect("one capture");
        assert_eq!(capture.display_text(), "missed");
        assert_eq!(harness.adapter.try_take_capture(), None);
    }

    #[test]
    fn a_recreation_skips_an_already_handled_sequence_and_captures_a_new_one() {
        let mut harness = start_fake_with(timings_with_backoff(
            Duration::from_millis(5),
            Duration::from_millis(10),
        ));
        {
            let mut data = lock(&harness.clipboard);
            data.formats = vec![(CF_TEXT, Some(b"handled".to_vec()))];
            data.sequence = Some(1);
        }
        harness.monitor.script_change();
        harness.await_wake();
        let capture = harness.adapter.try_take_capture().expect("one capture");
        assert_eq!(capture.display_text(), "handled");
        harness
            .monitor
            .wait_until("the monitor to wait again", |state| {
                (state.next_threads.len() >= 2).then_some(())
            });

        harness.monitor.script_error("monitor failed");
        wait_on_clipboard(
            &harness.clipboard,
            "the recreation probe to read the sequence",
            |data| data.observer_open_threads.len() >= 2 && data.sequence_reads >= 2,
        );
        assert_eq!(harness.adapter.try_take_capture(), None);
        assert!(harness.wakes.try_recv().is_err());
        assert_eq!(
            lock(&harness.clipboard).descriptor_reads,
            1,
            "the handled sequence was skipped without reading content"
        );

        harness
            .monitor
            .wait_until("the replacement monitor to wait", |state| {
                (state.create_threads.len() == 2 && state.next_threads.len() >= 3).then_some(())
            });
        {
            let mut data = lock(&harness.clipboard);
            data.formats = vec![(CF_TEXT, Some(b"new".to_vec()))];
            data.sequence = Some(2);
        }
        harness.monitor.script_change();
        harness.await_wake();
        let capture = harness.adapter.try_take_capture().expect("one capture");
        assert_eq!(capture.display_text(), "new");
        assert_eq!(harness.adapter.try_take_capture(), None);
    }

    #[test]
    fn clipboard_content_from_before_launch_is_skipped_and_newer_content_is_captured() {
        let mut harness = start_fake_with_sequence(Timings::default(), Some(5));
        {
            let mut data = lock(&harness.clipboard);
            data.formats = vec![(CF_TEXT, Some(b"old".to_vec()))];
            data.sequence = Some(5);
        }
        harness.monitor.script_change();
        wait_on_clipboard(&harness.clipboard, "the initial sequence probe", |data| {
            data.sequence_reads >= 1
        });
        assert_eq!(harness.adapter.try_take_capture(), None);
        assert!(harness.wakes.try_recv().is_err());
        assert_eq!(
            lock(&harness.clipboard).descriptor_reads,
            0,
            "pre-launch content was skipped without reading it"
        );

        {
            let mut data = lock(&harness.clipboard);
            data.formats = vec![(CF_TEXT, Some(b"new".to_vec()))];
            data.sequence = Some(6);
        }
        harness.monitor.script_change();
        harness.await_wake();
        let capture = harness.adapter.try_take_capture().expect("one capture");
        assert_eq!(capture.display_text(), "new");
        assert_eq!(harness.adapter.try_take_capture(), None);
    }

    #[test]
    fn stop_during_the_recovery_wait_ends_the_monitor_thread_promptly() {
        let FakeHarness {
            adapter, monitor, ..
        } = start_fake_with(timings_with_backoff(
            Duration::from_secs(30),
            Duration::from_secs(30),
        ));
        let monitor_thread = monitor.wait_until("the monitor to wait", |state| {
            state.next_threads.first().copied()
        });
        monitor.script_error("monitor failed");
        monitor.wait_until("the lost monitor to drop", |state| {
            (state.monitor_drops >= 1).then_some(())
        });
        thread::sleep(Duration::from_millis(20));
        let (done_tx, done_rx) = mpsc::channel();
        let dropper = thread::spawn(move || {
            drop(adapter);
            let _ = done_tx.send(());
        });

        done_rx
            .recv_timeout(WAIT_LIMIT)
            .expect("stop interrupts the 30 s recovery wait");
        dropper.join().expect("the dropping thread finishes");
        let (create_calls, port_drop_thread, stop_calls) = monitor.read(|state| {
            (
                state.port_create_calls,
                state.port_drop_thread,
                state.stop_calls,
            )
        });
        assert_eq!(create_calls, 1, "no replacement is created after stop");
        assert_eq!(port_drop_thread, Some(monitor_thread));
        assert_eq!(stop_calls, 0, "the stale lost-monitor handle was cleared");
    }

    #[test]
    fn stop_during_recovery_creation_stops_the_new_handle_and_ends_the_thread() {
        let FakeHarness {
            adapter,
            monitor,
            clipboard,
            ..
        } = start_fake_with(timings_with_backoff(
            Duration::from_millis(5),
            Duration::from_millis(10),
        ));
        let monitor_thread = monitor.wait_until("the monitor to wait", |state| {
            state.next_threads.first().copied()
        });
        let gate = monitor.block_create();
        monitor.script_error("monitor failed");
        monitor.wait_until("the replacement creation to block", |state| {
            (state.port_create_calls == 2 && state.create_threads.len() == 2).then_some(())
        });

        let (done_tx, done_rx) = mpsc::channel();
        let dropper = thread::spawn(move || {
            drop(adapter);
            let _ = done_tx.send(());
        });
        wait_on_clipboard(&clipboard, "the owner to stop", |data| {
            data.owner_exit_thread.is_some()
        });
        assert!(
            done_rx.try_recv().is_err(),
            "drop waits for the blocked monitor thread"
        );
        gate.open();
        done_rx
            .recv_timeout(WAIT_LIMIT)
            .expect("the monitor thread ends after creation unblocks");
        dropper.join().expect("the dropping thread finishes");

        let (
            create_threads,
            next_threads,
            stop_calls,
            stopped,
            monitor_exit_thread,
            port_drop_thread,
        ) = monitor.read(|state| {
            (
                state.create_threads.clone(),
                state.next_threads.clone(),
                state.stop_calls,
                state.stopped,
                state.monitor_exit_thread,
                state.port_drop_thread,
            )
        });
        assert_eq!(create_threads, vec![monitor_thread, monitor_thread]);
        assert_eq!(stop_calls, 1, "the new monitor handle was stopped");
        assert!(stopped);
        assert_eq!(
            next_threads.len(),
            1,
            "the replacement monitor never delivered a notification"
        );
        assert_eq!(monitor_exit_thread, Some(monitor_thread));
        assert_eq!(port_drop_thread, Some(monitor_thread));
    }

    #[test]
    fn a_panicking_monitor_creation_at_startup_reports_the_startup_thread_exited() {
        let monitor = FakeMonitorShared::new();
        monitor.panic_create();
        let clipboard = Arc::new(Mutex::new(ClipboardData::default()));

        let result = start_result(&monitor, &clipboard, Timings::default());

        assert_eq!(
            result.err(),
            Some(ShellError::Monitor("startup thread exited".to_owned()))
        );
        let monitor_thread = monitor
            .read(|state| state.create_thread)
            .expect("the monitor thread called create");
        assert_ne!(monitor_thread, thread::current().id());
        let (port_drop_thread, stop_calls) =
            monitor.read(|state| (state.port_drop_thread, state.stop_calls));
        assert_eq!(
            port_drop_thread,
            Some(monitor_thread),
            "the panicking monitor thread was joined before start returned"
        );
        assert_eq!(stop_calls, 0);
        let data = lock(&clipboard);
        assert!(data.writer_threads.is_empty(), "the owner never starts");
        assert!(data.observer_open_threads.is_empty());
    }

    #[test]
    fn a_panicking_owner_at_startup_reports_the_startup_thread_exited_and_joins_it() {
        let monitor = FakeMonitorShared::new();

        let result = FakeAdapter::start_with_owner_body(
            Timings::default(),
            FakeMonitorPort::new(Arc::clone(&monitor)),
            move |_thread| panic!("injected owner startup panic"),
        );

        assert_eq!(
            result.err(),
            Some(ShellError::Write("startup thread exited".to_owned()))
        );
        let monitor_thread = monitor
            .read(|state| state.create_thread)
            .expect("the monitor thread created a monitor");
        let (stop_calls, monitor_exit_thread, port_drop_thread) = monitor.read(|state| {
            (
                state.stop_calls,
                state.monitor_exit_thread,
                state.port_drop_thread,
            )
        });
        assert_eq!(stop_calls, 1);
        assert_eq!(monitor_exit_thread, Some(monitor_thread));
        assert_eq!(port_drop_thread, Some(monitor_thread));
    }

    fn wait_for_recorded_events(
        events: &Arc<Mutex<Vec<RecordedEvent>>>,
        count: usize,
        describe: &str,
    ) {
        let deadline = Instant::now() + WAIT_LIMIT;
        loop {
            if lock(events).len() >= count {
                return;
            }
            if Instant::now() >= deadline {
                panic!("timed out waiting for {describe}");
            }
            thread::sleep(Duration::from_millis(1));
        }
    }

    #[test]
    fn a_new_monitor_change_is_served_promptly_while_a_read_retry_waits() {
        let mut harness = start_fake_with(timings_with_read_retry([
            Duration::from_secs(30),
            Duration::from_secs(30),
            Duration::from_secs(30),
        ]));
        lock(&harness.clipboard).read_open_fails = true;
        harness.monitor.script_change();
        wait_on_clipboard(&harness.clipboard, "the first read to fail", |data| {
            !data.observer_open_threads.is_empty()
        });

        {
            let mut data = lock(&harness.clipboard);
            data.read_open_fails = false;
            data.formats = vec![(CF_TEXT, Some(b"fresh".to_vec()))];
            data.sequence = Some(2);
        }
        let triggered = Instant::now();
        harness.monitor.script_change();
        harness.await_wake();

        assert!(triggered.elapsed() < WAIT_LIMIT);
        let capture = harness.adapter.try_take_capture().expect("one capture");
        assert_eq!(capture.display_text(), "fresh");
        assert_eq!(harness.adapter.try_take_capture(), None);
        let dropped = Instant::now();
        drop(harness.adapter);
        assert!(dropped.elapsed() < WAIT_LIMIT);
    }

    #[test]
    fn dropping_the_adapter_during_a_read_retry_wait_ends_the_owner_promptly() {
        let harness = start_fake_with(timings_with_read_retry([
            Duration::from_secs(30),
            Duration::from_secs(30),
            Duration::from_secs(30),
        ]));
        lock(&harness.clipboard).read_open_fails = true;
        harness.monitor.script_change();
        wait_on_clipboard(&harness.clipboard, "the read to fail", |data| {
            !data.observer_open_threads.is_empty()
        });

        let FakeHarness {
            adapter, clipboard, ..
        } = harness;
        let (done_tx, done_rx) = mpsc::channel();
        let dropper = thread::spawn(move || {
            drop(adapter);
            let _ = done_tx.send(());
        });
        done_rx
            .recv_timeout(WAIT_LIMIT)
            .expect("stop ends the owner during the retry wait");
        dropper.join().expect("the dropping thread finishes");
        assert!(lock(&clipboard).owner_exit_thread.is_some());
    }

    fn assert_monitor_stopped_and_joined(monitor: &FakeMonitorShared, monitor_thread: ThreadId) {
        let (stop_calls, stopped, monitor_exit_thread, port_drop_thread) = monitor.read(|state| {
            (
                state.stop_calls,
                state.stopped,
                state.monitor_exit_thread,
                state.port_drop_thread,
            )
        });
        assert_eq!(stop_calls, 1, "the monitor stop handle was consumed");
        assert!(stopped, "the monitor was stopped");
        assert_eq!(monitor_exit_thread, Some(monitor_thread));
        assert_eq!(
            port_drop_thread,
            Some(monitor_thread),
            "the finished monitor was joined"
        );
    }

    #[test]
    fn dropping_the_adapter_with_a_stuck_owner_returns_at_the_limit_stops_both_and_logs_once() {
        let monitor = FakeMonitorShared::new();
        let gate = Gate::closed();
        let owner_gate = Arc::clone(&gate);
        let (started_tx, started_rx) = mpsc::channel();
        let (mailbox_tx, mailbox_rx) = mpsc::channel();
        let (finished_tx, finished_rx) = mpsc::channel();
        let shutdown_limit = Duration::from_millis(50);
        let timings = Timings {
            shutdown_limit,
            ..Timings::default()
        };
        let (subscriber, recorded) = RecordingSubscriber::new();
        let adapter = tracing::subscriber::with_default(subscriber, || {
            FakeAdapter::start_with_owner_body(
                timings,
                FakeMonitorPort::new(Arc::clone(&monitor)),
                move |thread| {
                    let OwnerThread { mailbox, ready, .. } = thread;
                    let _lease = mailbox.acquire_owner();
                    let _ = mailbox_tx.send(mailbox.clone());
                    let _ = ready.send(Ok(()));
                    let _ = started_tx.send(());
                    owner_gate.wait();
                    let _ = finished_tx.send(());
                },
            )
            .expect("the clipboard threads start")
        });
        let mailbox = mailbox_rx.recv_timeout(WAIT_LIMIT).expect("the mailbox");
        started_rx
            .recv_timeout(WAIT_LIMIT)
            .expect("the owner started");
        mailbox
            .write(CapturedContent::text("secret"))
            .expect("the owner is alive");
        let monitor_thread = monitor.wait_until("the monitor to wait", |state| {
            state.next_threads.first().copied()
        });

        let dropped = Instant::now();
        tracing::subscriber::with_default(
            RecordingSubscriber {
                events: Arc::clone(&recorded),
            },
            move || drop(adapter),
        );
        let elapsed = dropped.elapsed();
        assert!(
            elapsed >= shutdown_limit && elapsed < shutdown_limit + Duration::from_millis(500),
            "drop waited only up to the shutdown limit: {elapsed:?}"
        );

        assert_monitor_stopped_and_joined(&monitor, monitor_thread);
        assert_eq!(
            mailbox.write(CapturedContent::text("late")),
            Err(ShellError::Stopped),
            "the owner mailbox was stopped"
        );
        let events = lock(&recorded);
        assert_eq!(events.len(), 1, "the stuck owner is logged once");
        let event = &events[0];
        assert!(
            event.message.contains("rappel-clipboard-owner"),
            "the log names the owner thread: {}",
            event.message
        );
        assert!(event.fields.is_empty());
        assert!(!event.message.contains("secret"));
        assert!(
            event
                .fields
                .iter()
                .all(|(name, value)| !name.contains("secret") && !value.contains("secret"))
        );
        drop(events);
        assert!(
            finished_rx.try_recv().is_err(),
            "the stale owner handle was dropped without joining"
        );
        gate.open();
        finished_rx
            .recv_timeout(WAIT_LIMIT)
            .expect("the released owner finishes");
    }

    #[test]
    fn dropping_the_adapter_when_both_threads_finish_returns_promptly_and_logs_nothing() {
        let clipboard = Arc::new(Mutex::new(ClipboardData::default()));
        let shutdown_limit = Duration::from_secs(5);
        let timings = Timings {
            shutdown_limit,
            ..Timings::default()
        };
        let (harness, recorded) = start_logged_with(clipboard, timings, None);
        let monitor_thread = harness.monitor.wait_until("the monitor to wait", |state| {
            state.next_threads.first().copied()
        });
        let FakeHarness {
            adapter,
            monitor,
            clipboard,
            ..
        } = harness;

        let dropped = Instant::now();
        tracing::subscriber::with_default(
            RecordingSubscriber {
                events: Arc::clone(&recorded),
            },
            move || drop(adapter),
        );
        let elapsed = dropped.elapsed();
        assert!(
            elapsed < Duration::from_secs(1),
            "drop returned well before the generous shutdown limit: {elapsed:?}"
        );
        assert!(
            elapsed < shutdown_limit,
            "drop did not wait out the shutdown limit: {elapsed:?}"
        );
        assert!(lock(&recorded).is_empty(), "normal shutdown logs nothing");
        assert_monitor_stopped_and_joined(&monitor, monitor_thread);
        assert!(
            lock(&clipboard).owner_exit_thread.is_some(),
            "the finished owner was joined"
        );
    }

    #[test]
    fn dropping_the_adapter_with_a_stuck_monitor_returns_at_the_limit_stops_the_owner_and_logs_once()
     {
        let clipboard = Arc::new(Mutex::new(ClipboardData::default()));
        let shutdown_limit = Duration::from_millis(50);
        let timings = Timings {
            shutdown_limit,
            ..Timings::default()
        };
        let (harness, recorded) = start_logged_with(Arc::clone(&clipboard), timings, None);
        let monitor_thread = harness.monitor.wait_until("the monitor to wait", |state| {
            state.next_threads.first().copied()
        });
        let gate = Gate::closed();
        harness.monitor.script_gated_error(Arc::clone(&gate));
        harness
            .monitor
            .wait_until("the monitor error to block", |state| {
                state.gated_error_waiting.then_some(())
            });
        let FakeHarness {
            adapter,
            monitor,
            clipboard,
            ..
        } = harness;

        let dropped = Instant::now();
        tracing::subscriber::with_default(
            RecordingSubscriber {
                events: Arc::clone(&recorded),
            },
            move || drop(adapter),
        );
        let elapsed = dropped.elapsed();
        assert!(
            elapsed >= shutdown_limit && elapsed < shutdown_limit + Duration::from_millis(500),
            "drop waited only up to the shutdown limit: {elapsed:?}"
        );
        assert!(
            lock(&clipboard).owner_exit_thread.is_some(),
            "the owner stopped and was joined while the monitor stayed stuck"
        );
        let (stop_calls, stopped, monitor_exit_thread, port_drop_thread) = monitor.read(|state| {
            (
                state.stop_calls,
                state.stopped,
                state.monitor_exit_thread,
                state.port_drop_thread,
            )
        });
        assert_eq!(stop_calls, 1, "the monitor stop handle was consumed");
        assert!(stopped, "the monitor was stopped before waiting");
        assert_eq!(
            monitor_exit_thread, None,
            "the stale monitor handle was dropped without joining"
        );
        assert_eq!(port_drop_thread, None);

        let events = lock(&recorded);
        assert_eq!(events.len(), 1, "the stuck monitor is logged once");
        let event = &events[0];
        assert!(
            event.message.contains("rappel-clipboard-monitor"),
            "the log names the monitor thread: {}",
            event.message
        );
        assert!(
            !event.message.contains("rappel-clipboard-owner"),
            "the log does not name the owner thread: {}",
            event.message
        );
        assert!(event.fields.is_empty());
        drop(events);

        gate.open();
        monitor.wait_until("the released monitor to finish", |state| {
            (state.monitor_exit_thread.is_some() && state.port_drop_thread.is_some()).then_some(())
        });
        let (monitor_exit_thread, port_drop_thread) =
            monitor.read(|state| (state.monitor_exit_thread, state.port_drop_thread));
        assert_eq!(monitor_exit_thread, Some(monitor_thread));
        assert_eq!(port_drop_thread, Some(monitor_thread));
    }

    #[test]
    fn unwinding_drops_the_adapter_within_the_shutdown_limit_and_logs_once() {
        let monitor = FakeMonitorShared::new();
        let gate = Gate::closed();
        let owner_gate = Arc::clone(&gate);
        let (started_tx, started_rx) = mpsc::channel();
        let (finished_tx, finished_rx) = mpsc::channel();
        let shutdown_limit = Duration::from_millis(50);
        let timings = Timings {
            shutdown_limit,
            ..Timings::default()
        };
        let (subscriber, recorded) = RecordingSubscriber::new();
        let adapter = tracing::subscriber::with_default(subscriber, || {
            FakeAdapter::start_with_owner_body(
                timings,
                FakeMonitorPort::new(Arc::clone(&monitor)),
                move |thread| {
                    let OwnerThread { mailbox, ready, .. } = thread;
                    let _lease = mailbox.acquire_owner();
                    let _ = ready.send(Ok(()));
                    let _ = started_tx.send(());
                    owner_gate.wait();
                    let _ = finished_tx.send(());
                },
            )
            .expect("the clipboard threads start")
        });
        started_rx
            .recv_timeout(WAIT_LIMIT)
            .expect("the owner started");
        let monitor_thread = monitor.wait_until("the monitor to wait", |state| {
            state.next_threads.first().copied()
        });

        let dropped = Instant::now();
        let caught = tracing::subscriber::with_default(
            RecordingSubscriber {
                events: Arc::clone(&recorded),
            },
            move || {
                panic::catch_unwind(AssertUnwindSafe(|| {
                    let _adapter = adapter;
                    panic!("unwind");
                }))
            },
        );
        let elapsed = dropped.elapsed();
        assert!(caught.is_err(), "the panic was caught");
        assert!(
            elapsed >= shutdown_limit && elapsed < shutdown_limit + Duration::from_millis(500),
            "unwinding waited only up to the shutdown limit: {elapsed:?}"
        );
        assert!(
            finished_rx.try_recv().is_err(),
            "the stale owner handle was dropped without joining"
        );
        assert_monitor_stopped_and_joined(&monitor, monitor_thread);

        let events = lock(&recorded);
        assert_eq!(events.len(), 1, "the stuck owner is logged once");
        let event = &events[0];
        assert!(
            event.message.contains("rappel-clipboard-owner"),
            "the log names the owner thread: {}",
            event.message
        );
        assert!(
            !event.message.contains("rappel-clipboard-monitor"),
            "the log does not name the monitor thread: {}",
            event.message
        );
        assert!(event.fields.is_empty());
        drop(events);

        gate.open();
        finished_rx
            .recv_timeout(WAIT_LIMIT)
            .expect("the released owner finishes");
    }

    #[test]
    fn an_unexpected_owner_end_rejects_in_progress_and_queued_writes_once() {
        let clipboard = Arc::new(Mutex::new(ClipboardData::default()));
        {
            let mut data = lock(&clipboard);
            data.formats = vec![(CF_TEXT, Some(b"secret".to_vec()))];
            data.sequence = Some(1);
            data.read_open_fails = true;
        }
        let timings = timings_with_read_retry([
            Duration::from_secs(30),
            Duration::from_secs(30),
            Duration::from_secs(30),
        ]);
        let (mut harness, recorded) = start_logged_with(clipboard, timings, None);
        harness.monitor.script_change();
        wait_on_clipboard(&harness.clipboard, "the first read to fail", |data| {
            !data.observer_open_threads.is_empty()
        });
        let opens_before = lock(&harness.clipboard).observer_open_threads.len();
        let gate = Gate::closed();
        {
            let mut data = lock(&harness.clipboard);
            data.read_open_fails = false;
            data.open_gate = Some(Arc::clone(&gate));
        }
        harness
            .adapter
            .write(CapturedContent::text("secret first"))
            .expect("the owner is alive");
        harness
            .adapter
            .write(CapturedContent::text("secret second"))
            .expect("the owner is alive");
        wait_on_clipboard(
            &harness.clipboard,
            "the in-progress write to block",
            |data| data.observer_open_threads.len() > opens_before,
        );
        harness.wake_control.panic_next();
        gate.open();

        harness.await_wake();
        harness.await_wake();
        assert_eq!(
            harness.adapter.try_take_restore_outcome(),
            Some(RestoreOutcome::Rejected)
        );
        assert_eq!(
            harness.adapter.try_take_restore_outcome(),
            Some(RestoreOutcome::Rejected)
        );
        assert_eq!(harness.adapter.try_take_restore_outcome(), None);
        assert!(harness.wakes.try_recv().is_err());
        assert_eq!(
            harness.adapter.write(CapturedContent::text("late")),
            Err(ShellError::Stopped)
        );
        wait_for_recorded_events(&recorded, 1, "the unexpected owner end log");
        let events = lock(&recorded);
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].message, "clipboard owner ended unexpectedly");
        assert!(events[0].fields.is_empty());
        for event in events.iter() {
            assert!(!event.message.contains("secret"));
            assert!(
                event
                    .fields
                    .iter()
                    .all(|(name, value)| { !name.contains("secret") && !value.contains("secret") })
            );
        }
        drop(events);
        drop(harness.adapter);
    }

    #[test]
    fn an_unexpected_owner_end_after_a_completed_write_does_not_reject_it_again() {
        let clipboard = Arc::new(Mutex::new(ClipboardData::default()));
        let (mut harness, recorded) = start_logged_with(clipboard, Timings::default(), None);
        harness
            .adapter
            .write(CapturedContent::text("secret done"))
            .expect("the owner is alive");
        harness.await_wake();
        assert_eq!(
            harness.adapter.try_take_restore_outcome(),
            Some(RestoreOutcome::Accepted)
        );

        {
            let mut data = lock(&harness.clipboard);
            data.formats = vec![(CF_TEXT, Some(b"new".to_vec()))];
            data.sequence = Some(2);
        }
        harness.wake_control.panic_next();
        harness.monitor.script_change();
        wait_for_recorded_events(&recorded, 1, "the unexpected owner end log");

        assert_eq!(harness.adapter.try_take_restore_outcome(), None);
        assert!(harness.wakes.try_recv().is_err());
        let events = lock(&recorded);
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].message, "clipboard owner ended unexpectedly");
        assert!(events[0].fields.is_empty());
        assert!(!events[0].message.contains("secret"));
        drop(events);
        drop(harness.adapter);
    }

    #[test]
    fn a_normal_stop_lets_the_in_progress_write_finish_and_drops_queued_writes_without_outcome() {
        let clipboard = Arc::new(Mutex::new(ClipboardData::default()));
        let gate = Gate::closed();
        lock(&clipboard).write_open_gate = Some(Arc::clone(&gate));
        let (mut harness, recorded) = start_logged_with(clipboard, Timings::default(), None);
        harness
            .adapter
            .write(CapturedContent::text("secret in progress"))
            .expect("the owner is alive");
        harness
            .adapter
            .write(CapturedContent::text("secret queued"))
            .expect("the owner is alive");
        wait_on_clipboard(
            &harness.clipboard,
            "the in-progress write to block",
            |data| !data.writer_threads.is_empty(),
        );

        harness.adapter.mailbox.stop();
        gate.open();
        harness.await_wake();
        assert_eq!(
            harness.adapter.try_take_restore_outcome(),
            Some(RestoreOutcome::Accepted)
        );
        assert_eq!(harness.adapter.try_take_restore_outcome(), None);
        assert!(harness.wakes.try_recv().is_err());
        wait_on_clipboard(&harness.clipboard, "the stopped owner to exit", |data| {
            data.owner_exit_thread.is_some()
        });
        assert!(
            lock(&recorded).is_empty(),
            "normal stop logs no unexpected owner end"
        );

        let dropped = Instant::now();
        drop(harness.adapter);
        assert!(dropped.elapsed() < Duration::from_secs(1));
    }

    #[test]
    fn dropping_the_adapter_lets_the_in_progress_write_finish_and_drops_queued_writes() {
        let clipboard = Arc::new(Mutex::new(ClipboardData::default()));
        let gate = Gate::closed();
        lock(&clipboard).write_open_gate = Some(Arc::clone(&gate));
        let (harness, recorded) = start_logged_with(clipboard, Timings::default(), None);
        let FakeHarness {
            adapter,
            monitor,
            clipboard,
            wakes,
            ..
        } = harness;
        let mailbox = adapter.mailbox.clone();
        adapter
            .write(CapturedContent::text("secret in progress"))
            .expect("the owner is alive");
        adapter
            .write(CapturedContent::text("secret queued"))
            .expect("the owner is alive");
        wait_on_clipboard(&clipboard, "the in-progress write to block", |data| {
            !data.writer_threads.is_empty()
        });
        let monitor_thread = monitor
            .read(|state| state.create_thread)
            .expect("the monitor thread created a monitor");

        let (done_tx, done_rx) = mpsc::channel();
        let dropper = thread::spawn(move || {
            drop(adapter);
            let _ = done_tx.send(());
        });
        monitor.wait_until("shutdown to stop the monitor", |state| {
            state.stopped.then_some(())
        });
        assert_eq!(
            mailbox.write(CapturedContent::text("late")),
            Err(ShellError::Stopped)
        );
        gate.open();
        done_rx
            .recv_timeout(WAIT_LIMIT)
            .expect("the dropped adapter finishes");
        dropper.join().expect("the dropping thread finishes");

        assert!(wakes.try_recv().is_ok(), "the in-progress write wakes once");
        assert!(
            wakes.try_recv().is_err(),
            "the queued write yields no outcome or wake"
        );
        assert_eq!(
            lock(&clipboard).writer_threads.len(),
            5,
            "only the in-progress restore wrote to the clipboard"
        );
        assert!(
            lock(&recorded).is_empty(),
            "a normal drop logs no unexpected owner end"
        );
        let (stop_calls, monitor_exit_thread, port_drop_thread) = monitor.read(|state| {
            (
                state.stop_calls,
                state.monitor_exit_thread,
                state.port_drop_thread,
            )
        });
        assert_eq!(stop_calls, 1);
        assert_eq!(monitor_exit_thread, Some(monitor_thread));
        assert_eq!(port_drop_thread, Some(monitor_thread));
    }

    #[test]
    fn an_exhausted_busy_clipboard_logs_one_content_free_error() {
        let clipboard = Arc::new(Mutex::new(ClipboardData::default()));
        {
            let mut data = lock(&clipboard);
            data.formats = vec![(CF_TEXT, Some(b"secret".to_vec()))];
            data.sequence = Some(1);
            data.read_open_fails = true;
        }
        let timings = timings_with_read_retry([
            Duration::from_millis(2),
            Duration::from_millis(3),
            Duration::from_millis(4),
        ]);
        let (mut harness, recorded) = start_logged_with(clipboard, timings, None);
        harness.monitor.script_change();

        wait_for_recorded_events(&recorded, 1, "the unreadable copy log");
        {
            let events = lock(&recorded);
            assert_eq!(events.len(), 1, "no further log after giving up");
            assert_eq!(events[0].message, "clipboard copy could not be read");
            assert!(events[0].fields.is_empty());
            for event in events.iter() {
                assert!(!event.message.contains("secret"));
                assert!(event.fields.iter().all(|(name, value)| {
                    !name.contains("secret") && !value.contains("secret")
                }));
            }
        }
        assert!(harness.adapter.try_take_capture().is_none());
        assert!(harness.wakes.try_recv().is_err());
        assert_eq!(
            lock(&harness.clipboard).observer_open_threads.len(),
            4,
            "one initial read and three retries"
        );
        let dropped = Instant::now();
        drop(harness.adapter);
        assert!(dropped.elapsed() < WAIT_LIMIT);
    }

    #[test]
    fn restore_failures_are_logged_without_clipboard_content() {
        let clipboard = Arc::new(Mutex::new(ClipboardData::default()));
        lock(&clipboard).empty_fails = true;
        let (mut adapter, wakes, recorded) = start_logged(Arc::clone(&clipboard));

        adapter
            .write(CapturedContent::text("secret"))
            .expect("the owner is alive");
        wakes
            .recv_timeout(WAIT_LIMIT)
            .expect("the UI is woken for the outcome");
        assert_eq!(
            adapter.try_take_restore_outcome(),
            Some(RestoreOutcome::Rejected)
        );
        drop(adapter);

        let events = lock(&recorded);
        assert_eq!(events.len(), 1, "one empty failure logs once");
        assert_eq!(
            events[0].message,
            "clipboard restore could not empty the clipboard"
        );
        assert!(events[0].fields.is_empty());
        for event in events.iter() {
            assert!(!event.message.contains("secret"));
            assert!(
                event
                    .fields
                    .iter()
                    .all(|(_, value)| !value.contains("secret"))
            );
        }
    }

    #[test]
    fn a_failed_format_is_logged_by_id_without_clipboard_content() {
        let clipboard = Arc::new(Mutex::new(ClipboardData::default()));
        lock(&clipboard).failing_sets = vec![CF_UNICODETEXT];
        let (mut adapter, wakes, recorded) = start_logged(Arc::clone(&clipboard));

        adapter
            .write(CapturedContent::text("secret content"))
            .expect("the owner is alive");
        wakes
            .recv_timeout(WAIT_LIMIT)
            .expect("the UI is woken for the outcome");
        assert_eq!(
            adapter.try_take_restore_outcome(),
            Some(RestoreOutcome::Rejected)
        );
        drop(adapter);

        let events = lock(&recorded);
        assert_eq!(events.len(), 1);
        assert_eq!(
            events[0].message,
            "clipboard restore could not write a clipboard format"
        );
        assert_eq!(
            events[0].fields,
            vec![("format_id".to_owned(), CF_UNICODETEXT.to_string())]
        );
        for event in events.iter() {
            assert!(!event.message.contains("secret"));
            assert!(
                event
                    .fields
                    .iter()
                    .all(|(_, value)| !value.contains("secret"))
            );
        }
    }
}
