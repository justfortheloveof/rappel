//! Platform-independent clipboard thread supervision.
//!
//! The Win32 monitor and clipboard operations sit behind small ports so the
//! startup, stop and wake behaviour runs unchanged on the host with scripted
//! fakes.

use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender, SyncSender};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use rappel_core::{CapturedContent, RestoreOutcome, ShellError, WakeSignal};

use super::budget::SharedSizeBudget;
use super::capture_policy::TextDecoder;
use super::mailbox::Mailbox;
use super::owner::{ClipboardObserver, Owner, OwnerOutputs};
use super::restore::{ClipboardWrite, RestoreFailure};
use super::timings::Timings;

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

/// The clipboard threads and the Size budget they read, behind one handle.
pub(crate) struct ClipboardAdapter<M>
where
    M: ClipboardMonitorPort,
{
    mailbox: Mailbox,
    captures: Receiver<CapturedContent>,
    outcomes: Receiver<RestoreOutcome>,
    shutdown: Option<<<M as ClipboardMonitorPort>::Monitor as ClipboardMonitor>::Stop>,
    monitor: Option<JoinHandle<()>>,
    owner: Option<JoinHandle<()>>,
}

impl<M> Drop for ClipboardAdapter<M>
where
    M: ClipboardMonitorPort,
{
    fn drop(&mut self) {
        self.mailbox.stop();
        if let Some(stop) = self.shutdown.take() {
            stop.stop();
        }
        if let Some(owner) = self.owner.take() {
            let _ = owner.join();
        }
        if let Some(monitor) = self.monitor.take() {
            let _ = monitor.join();
        }
    }
}

impl<M> ClipboardAdapter<M>
where
    M: ClipboardMonitorPort + Send + 'static,
{
    pub(crate) fn start_with<O, D, W>(
        wake: WakeSignal,
        budget: SharedSizeBudget,
        timings: Timings,
        port: M,
        ports: OwnerPorts<O, D, W>,
    ) -> Result<Self, ShellError>
    where
        O: ClipboardObserver + Send + 'static,
        D: TextDecoder + Send + 'static,
        W: ClipboardWrite + Send + 'static,
    {
        Self::start_with_owner_body(timings, port, move |mailbox, captures, outcomes, ready| {
            run_owner(mailbox, captures, outcomes, budget, wake, ready, ports)
        })
    }

    fn start_with_owner_body<F>(
        timings: Timings,
        port: M,
        owner_body: F,
    ) -> Result<Self, ShellError>
    where
        F: FnOnce(
                Mailbox,
                Sender<CapturedContent>,
                Sender<RestoreOutcome>,
                SyncSender<Result<(), String>>,
            ) + Send
            + 'static,
    {
        let mailbox = Mailbox::new();
        let (capture_tx, captures) = mpsc::channel();
        let (outcome_tx, outcomes) = mpsc::channel();
        let dispatch = tracing::dispatcher::get_default(Clone::clone);

        let (monitor_ready_tx, monitor_ready_rx) = mpsc::sync_channel(1);
        let monitor_mailbox = mailbox.clone();
        let monitor_dispatch = dispatch.clone();
        let monitor = thread::Builder::new()
            .name("rappel-clipboard-monitor".to_owned())
            .spawn(move || {
                tracing::dispatcher::with_default(&monitor_dispatch, || {
                    run_monitor(port, monitor_mailbox, monitor_ready_tx)
                })
            })
            .map_err(|err| ShellError::Monitor(err.to_string()))?;

        let stop = match await_ready(
            &monitor_ready_rx,
            timings.start_timeout,
            ShellError::Monitor,
        ) {
            Ok(Ok(stop)) => stop,
            Ok(Err(message)) => {
                // The monitor reported its failure and returned.
                let _ = monitor.join();
                return Err(ShellError::Monitor(message));
            }
            // A timed-out monitor may be stuck in creation with no stop
            // handle; a disconnected channel means its thread already exited.
            Err(error) => return Err(error),
        };

        let (owner_ready_tx, owner_ready_rx) = mpsc::sync_channel(1);
        let owner_mailbox = mailbox.clone();
        let owner_dispatch = dispatch;
        let owner = thread::Builder::new()
            .name("rappel-clipboard-owner".to_owned())
            .spawn(move || {
                tracing::dispatcher::with_default(&owner_dispatch, || {
                    owner_body(owner_mailbox, capture_tx, outcome_tx, owner_ready_tx)
                })
            });
        let owner = match owner {
            Ok(owner) => owner,
            Err(err) => {
                stop_threads(&mailbox, stop, monitor);
                return Err(ShellError::Write(err.to_string()));
            }
        };

        match await_ready(&owner_ready_rx, timings.start_timeout, ShellError::Write) {
            Ok(Ok(())) => {}
            Ok(Err(message)) => {
                stop_threads(&mailbox, stop, monitor);
                let _ = owner.join();
                return Err(ShellError::Write(message));
            }
            Err(error) => {
                // A timed-out owner may still be stuck before reporting and
                // cannot be waited on; a disconnected one has already exited.
                stop_threads(&mailbox, stop, monitor);
                return Err(error);
            }
        }

        Ok(Self {
            mailbox,
            captures,
            outcomes,
            shutdown: Some(stop),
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

/// Signals the mailbox and monitor, then joins the monitor thread.
fn stop_threads<S: MonitorStop>(mailbox: &Mailbox, stop: S, monitor: JoinHandle<()>) {
    mailbox.stop();
    stop.stop();
    let _ = monitor.join();
}

/// Waits for a startup report without waiting forever on a panicked thread.
fn await_ready<T>(
    ready: &Receiver<Result<T, String>>,
    timeout: Duration,
    map: fn(String) -> ShellError,
) -> Result<Result<T, String>, ShellError> {
    match ready.recv_timeout(timeout) {
        Ok(report) => Ok(report),
        Err(RecvTimeoutError::Timeout) => Err(map("startup timed out".to_owned())),
        Err(RecvTimeoutError::Disconnected) => Err(map("startup thread exited".to_owned())),
    }
}

/// `Monitor` is created here and never moved: its window belongs to this thread.
fn run_monitor<M>(
    mut port: M,
    mailbox: Mailbox,
    ready: SyncSender<Result<<M::Monitor as ClipboardMonitor>::Stop, String>>,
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
    if ready.send(Ok(stop)).is_err() {
        return;
    }

    loop {
        match monitor.next() {
            Ok(MonitorSignal::Changed) => mailbox.request_change(),
            Ok(MonitorSignal::Stopped) => break,
            Err(_) => break,
        }
    }
}

/// Only this thread calls into the clipboard, reads or writes it and samples its
/// sequence number; the monitor only raises the mailbox change flag.
fn run_owner<O, D, W>(
    mailbox: Mailbox,
    captures: Sender<CapturedContent>,
    outcomes: Sender<RestoreOutcome>,
    budget: SharedSizeBudget,
    wake: WakeSignal,
    ready: SyncSender<Result<(), String>>,
    ports: OwnerPorts<O, D, W>,
) where
    O: ClipboardObserver,
    D: TextDecoder,
    W: ClipboardWrite,
{
    let _lease = mailbox.acquire_owner();
    if ready.send(Ok(())).is_err() {
        return;
    }

    let outputs = ChannelOutputs {
        captures,
        outcomes,
        wake,
    };
    let OwnerPorts {
        observer,
        decoder,
        writer,
    } = ports;
    let owner = Owner::new(mailbox, budget, observer, decoder, writer, outputs);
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

    #[derive(Default)]
    struct MonitorState {
        create_result: Option<Result<(), String>>,
        create_gate: Option<Arc<Gate>>,
        events: VecDeque<Result<MonitorSignal, String>>,
        stopped: bool,
        port_create_calls: usize,
        create_thread: Option<ThreadId>,
        stop_handle_thread: Option<ThreadId>,
        next_threads: Vec<ThreadId>,
        stop_calls: usize,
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
            self.update(|state| state.events.push_back(Ok(MonitorSignal::Changed)));
        }

        fn fail_create(&self, message: &str) {
            self.update(|state| state.create_result = Some(Err(message.to_owned())));
        }

        fn block_create(&self) -> Arc<Gate> {
            let gate = Gate::closed();
            self.update(|state| state.create_gate = Some(Arc::clone(&gate)));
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
            let (gate, result) = self.shared.update(|state| {
                state.port_create_calls += 1;
                state.create_thread = Some(thread::current().id());
                (state.create_gate.clone(), state.create_result.clone())
            });
            if let Some(gate) = gate {
                gate.wait();
            }
            match result {
                Some(Err(message)) => Err(message),
                Some(Ok(())) | None => Ok(FakeMonitor {
                    shared: Arc::clone(&self.shared),
                }),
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
    }

    impl Drop for FakeMonitor {
        fn drop(&mut self) {
            self.shared.update(|state| {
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
            FakeMonitorStop {
                shared: Arc::clone(&self.shared),
            }
        }

        fn next(&mut self) -> Result<MonitorSignal, String> {
            let mut state = lock(&self.shared.state);
            state.next_threads.push(thread::current().id());
            loop {
                if state.stopped {
                    return Ok(MonitorSignal::Stopped);
                }
                if let Some(event) = state.events.pop_front() {
                    return event;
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
        sequence: Option<u32>,
        read_open_fails: bool,
        write_open_fails: bool,
        empty_fails: bool,
        failing_sets: Vec<u32>,
        close_fails: bool,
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
            let mut data = lock(&self.shared);
            data.observer_open_threads.push(thread::current().id());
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
            let data = lock(&self.shared);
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
            lock(&self.shared).sequence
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
            let mut data = lock(&self.shared);
            data.writer_threads.push(thread::current().id());
            !data.write_open_fails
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
    }

    impl FakeHarness {
        fn await_wake(&self) {
            self.wakes
                .recv_timeout(WAIT_LIMIT)
                .expect("the UI is woken");
        }
    }

    fn wake_channel() -> (WakeSignal, Receiver<()>) {
        let (sender, receiver) = mpsc::channel();
        let wake: WakeSignal = Arc::new(move || {
            let _ = sender.send(());
        });
        (wake, receiver)
    }

    fn budget() -> SharedSizeBudget {
        SharedSizeBudget::new(SizeBudget::new(1024))
    }

    fn start_fake_with(timings: Timings) -> FakeHarness {
        let monitor = FakeMonitorShared::new();
        let clipboard = Arc::new(Mutex::new(ClipboardData::default()));
        let (wake, wakes) = wake_channel();
        let adapter = FakeAdapter::start_with(
            wake,
            budget(),
            timings,
            FakeMonitorPort::new(Arc::clone(&monitor)),
            fake_ports(&clipboard),
        )
        .expect("the clipboard threads start");
        FakeHarness {
            adapter,
            monitor,
            clipboard,
            wakes,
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
        let (wake, _wakes) = wake_channel();
        FakeAdapter::start_with(
            wake,
            budget(),
            timings,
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
            move |_mailbox, _captures, _outcomes, ready| {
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
                move |_mailbox, _captures, _outcomes, ready| {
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
            move |_mailbox, _captures, _outcomes, _ready| {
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
            Err(ShellError::Monitor("startup thread exited".to_owned()))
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
            Err(ShellError::Write("startup thread exited".to_owned()))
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
            Ok(Ok(()))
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
            Ok(Err("monitor unavailable".to_owned()))
        );
    }

    #[test]
    fn a_timed_out_monitor_readiness_channel_maps_to_monitor() {
        let (_sender, receiver) = mpsc::sync_channel::<Result<(), String>>(1);

        assert_eq!(
            await_ready(&receiver, Duration::from_millis(10), ShellError::Monitor),
            Err(ShellError::Monitor("startup timed out".to_owned()))
        );
    }

    #[test]
    fn a_timed_out_write_readiness_channel_maps_to_write() {
        let (_sender, receiver) = mpsc::sync_channel::<Result<(), String>>(1);

        assert_eq!(
            await_ready(&receiver, Duration::from_millis(10), ShellError::Write),
            Err(ShellError::Write("startup timed out".to_owned()))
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
        let monitor = FakeMonitorShared::new();
        let (wake, wakes) = wake_channel();
        let (subscriber, recorded) = RecordingSubscriber::new();
        let adapter = tracing::subscriber::with_default(subscriber, || {
            FakeAdapter::start_with(
                wake,
                budget(),
                Timings::default(),
                FakeMonitorPort::new(Arc::clone(&monitor)),
                fake_ports(&clipboard),
            )
            .expect("the clipboard threads start")
        });
        (adapter, wakes, recorded)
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
