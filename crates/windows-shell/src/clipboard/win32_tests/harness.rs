//! Shell harness, wake signal and bounded waits for real clipboard tests.

use std::collections::VecDeque;
use std::panic::{self, AssertUnwindSafe};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::thread::ThreadId;
use std::time::{Duration, Instant};

use rappel_core::{
    CapturedContent, Kind, NativeShell, RestoreOutcome, ShellError, SizeBudget, WakeSignal,
};

use crate::WindowsShell;

use super::super::budget::SharedSizeBudget;
use super::super::echo::Sequence;
use super::super::platform::{
    RawClipboard, Win32Monitor, Win32MonitorPort, Win32MonitorStop, Win32Observer,
};
use super::super::restore::ClipboardWrite;
use super::super::supervisor::{
    ClipboardAdapter, ClipboardMonitor, ClipboardMonitorPort, ClipboardStart, MonitorSignal,
    MonitorStop, OwnerPorts,
};
use super::super::timings::Timings;
use super::super::win32_decoder::Win32TextDecoder;
use super::fixture::{Fixture, FixtureItem};
use super::{EVENT_DEADLINE, QUIET_PERIOD, SHUTDOWN_DEADLINE, SuiteGuard, TimeoutReport};

/// A signal counter that wakes bounded waits without losing notifications.
pub(super) struct WakeHandle {
    state: Arc<(Mutex<u64>, Condvar)>,
}

impl WakeHandle {
    fn new() -> Self {
        Self {
            state: Arc::new((Mutex::new(0), Condvar::new())),
        }
    }

    fn lock(&self) -> MutexGuard<'_, u64> {
        self.state
            .0
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// Builds a wake callback that increments the generation and wakes waiters.
    pub(super) fn wake_signal(&self) -> WakeSignal {
        let state = Arc::clone(&self.state);
        Arc::new(move || {
            let mut generation = state
                .0
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            *generation = generation.wrapping_add(1);
            state.1.notify_all();
        })
    }

    /// Number of wake calls observed so far.
    pub(super) fn count(&self) -> u64 {
        *self.lock()
    }

    /// Waits until the generation moves past `last_generation` or `timeout`
    /// elapses.
    pub(super) fn wait_for_change(&self, last_generation: u64, timeout: Duration) -> bool {
        let deadline = Instant::now() + timeout;
        let mut generation = self.lock();
        loop {
            if *generation != last_generation {
                return true;
            }
            let now = Instant::now();
            if now >= deadline {
                return false;
            }
            let remaining = deadline.saturating_duration_since(now);
            let (next, wait_result) = self
                .state
                .1
                .wait_timeout(generation, remaining)
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            generation = next;
            if wait_result.timed_out() && *generation == last_generation {
                return false;
            }
        }
    }
}

/// One event captured by the local recording subscriber.
#[derive(Clone, Debug)]
pub(super) struct RecordedEvent {
    pub(super) level: tracing::Level,
    pub(super) message: String,
    pub(super) fields: Vec<(String, String)>,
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

    fn lock_events(&self) -> MutexGuard<'_, Vec<RecordedEvent>> {
        self.events
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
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
            fn record_debug(&mut self, field: &tracing::field::Field, value: &dyn std::fmt::Debug) {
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

        let level = *event.metadata().level();
        let mut visitor = EventVisitor {
            message: String::new(),
            fields: Vec::new(),
        };
        event.record(&mut visitor);
        self.lock_events().push(RecordedEvent {
            level,
            message: visitor.message,
            fields: visitor.fields,
        });
    }

    fn enter(&self, _span: &tracing::span::Id) {}

    fn exit(&self, _span: &tracing::span::Id) {}
}

/// One started shell, its fixture, the queues already drained from it and the
/// suite lock held until the harness drops.
pub(super) struct ShellHarness {
    shell: WindowsShell,
    wake: WakeHandle,
    fixture: Fixture,
    pending_captures: VecDeque<CapturedContent>,
    pending_outcomes: VecDeque<RestoreOutcome>,
    _suite: SuiteGuard,
}

impl ShellHarness {
    /// Clears the clipboard, then starts the real Windows shell while holding
    /// the suite lock.
    pub(super) fn start(suite: SuiteGuard, size_budget: SizeBudget) -> Self {
        let fixture = Fixture::new();
        Self::start_fixture(
            suite,
            size_budget,
            fixture,
            "failed to start the Windows shell",
        )
    }

    /// Clears the clipboard, sets `blocks` on the fixture, then starts the real
    /// Windows shell while holding the suite lock.
    pub(super) fn start_with_blocks(
        suite: SuiteGuard,
        size_budget: SizeBudget,
        case: &str,
        blocks: &[(u32, Vec<u8>)],
    ) -> Self {
        let fixture = Fixture::new();
        set_fixture_blocks(&fixture, case, blocks);
        let context = format!("{case}: failed to start the Windows shell");
        Self::start_fixture(suite, size_budget, fixture, &context)
    }

    fn start_fixture(
        suite: SuiteGuard,
        size_budget: SizeBudget,
        fixture: Fixture,
        context: &str,
    ) -> Self {
        let mut harness = Self {
            shell: WindowsShell::new(),
            wake: WakeHandle::new(),
            fixture,
            pending_captures: VecDeque::new(),
            pending_outcomes: VecDeque::new(),
            _suite: suite,
        };
        if let Err(error) =
            NativeShell::start(&mut harness.shell, harness.wake.wake_signal(), size_budget)
        {
            let state = harness.state_summary();
            panic!("{context}: {error}; {state}");
        }
        harness
    }

    pub(super) fn fixture(&self) -> &Fixture {
        &self.fixture
    }

    /// Replaces the size budget the next capture reads.
    pub(super) fn set_size_budget(&self, size_budget: SizeBudget) {
        NativeShell::set_size_budget(&self.shell, size_budget);
    }

    /// Replaces the clipboard content with a case's raw blocks and reports the
    /// case and clipboard state on failure.
    pub(super) fn set_blocks(&self, case: &str, blocks: &[(u32, Vec<u8>)]) {
        set_fixture_blocks(&self.fixture, case, blocks);
    }

    /// Replaces the clipboard content with a case's items and reports the case
    /// and clipboard state on failure.
    pub(super) fn set_items(&self, case: &str, items: &[FixtureItem]) {
        if let Err(error) = self.fixture.try_set_items(items) {
            let clipboard = self.clipboard_summary();
            panic!("{case}: could not set clipboard items: {error}; clipboard: {clipboard}");
        }
    }

    /// Queues a write through the public shell interface.
    pub(super) fn write(&self, content: CapturedContent) -> Result<(), ShellError> {
        NativeShell::write(&self.shell, content)
    }

    /// Drains one capture, waiting no longer than the event deadline.
    pub(super) fn await_capture(&mut self, row: &str) -> CapturedContent {
        if let Some(capture) = self.pending_captures.pop_front() {
            return capture;
        }
        self.wait_bounded(row, "a clipboard capture", |harness| {
            harness.drain_queues();
            harness.pending_captures.pop_front()
        })
    }

    /// Waits for the expected wake and one text capture, asserting its exact
    /// display text.
    pub(super) fn await_text_capture(
        &mut self,
        row: &str,
        expected_text: &str,
        expected_wakes: u64,
    ) {
        let started = Instant::now();
        let condition = format!("a text capture after {expected_wakes} wake(s)");
        let capture = self.wait_bounded(row, &condition, |harness| {
            harness.drain_queues();
            if harness.wake.count() < expected_wakes {
                return None;
            }
            harness.pending_captures.pop_front()
        });
        let wakes = self.wake.count();
        let kind = capture.kind();
        let display_text = capture.display_text();
        if wakes != expected_wakes || kind != Kind::Text || display_text != expected_text {
            let state = self.state_summary();
            panic!(
                "{row}: expected {condition} with exactly {expected_wakes} wake(s), Kind::Text and display text {expected_text:?} after {:.3}s (deadline {:.3}s); observed wakes: {wakes}, kind: {kind:?}, display text: {display_text:?}; {state}",
                started.elapsed().as_secs_f64(),
                EVENT_DEADLINE.as_secs_f64(),
            );
        }
    }

    /// Asserts no capture, restore outcome or wake arrives during the quiet
    /// period.
    pub(super) fn assert_quiet(&mut self, row: &str, expected_wakes: u64) {
        let started = Instant::now();
        self.drain_queues();
        let generation = self.wake.count();
        if !self.pending_captures.is_empty()
            || !self.pending_outcomes.is_empty()
            || generation != expected_wakes
        {
            self.panic_not_quiet(row, started.elapsed(), expected_wakes);
        }
        let _ = self.wake.wait_for_change(generation, QUIET_PERIOD);
        let elapsed = started.elapsed();
        self.drain_queues();
        let wakes = self.wake.count();
        if wakes != generation
            || !self.pending_captures.is_empty()
            || !self.pending_outcomes.is_empty()
        {
            self.panic_not_quiet(row, elapsed, expected_wakes);
        }
    }

    fn panic_not_quiet(&self, row: &str, elapsed: Duration, expected_wakes: u64) {
        let state = self.state_summary();
        panic!(
            "{row}: expected no capture, restore outcome or wake during the quiet period (elapsed {:.3}s, deadline {:.3}s, expected wakes {expected_wakes}); {state}",
            elapsed.as_secs_f64(),
            QUIET_PERIOD.as_secs_f64(),
        );
    }

    /// Drains one restore outcome, waiting no longer than the event deadline.
    pub(super) fn await_restore_outcome(&mut self, row: &str) -> RestoreOutcome {
        if let Some(outcome) = self.pending_outcomes.pop_front() {
            return outcome;
        }
        self.wait_bounded(row, "a restore outcome", |harness| {
            harness.drain_queues();
            harness.pending_outcomes.pop_front()
        })
    }

    /// Stops the clipboard threads; repeated calls are harmless.
    pub(super) fn shutdown(&mut self) {
        NativeShell::shutdown(&mut self.shell);
    }

    /// Starts the shell again on the same wake handle after a shutdown.
    pub(super) fn restart(&mut self, row: &str, size_budget: SizeBudget) {
        if let Err(error) =
            NativeShell::start(&mut self.shell, self.wake.wake_signal(), size_budget)
        {
            let state = self.state_summary();
            panic!("{row}: failed to restart the Windows shell: {error}; {state}");
        }
    }

    /// Stops the clipboard threads and asserts shutdown returns within the
    /// bound for the production default shutdown limit.
    pub(super) fn shutdown_within_deadline(&mut self, row: &str) {
        let started = Instant::now();
        NativeShell::shutdown(&mut self.shell);
        let elapsed = started.elapsed();
        if elapsed > SHUTDOWN_DEADLINE {
            let state = self.state_summary();
            panic!(
                "{row}: shutdown took {:.3}s, exceeding the {:.3}s deadline; {state}",
                elapsed.as_secs_f64(),
                SHUTDOWN_DEADLINE.as_secs_f64(),
            );
        }
    }

    fn drain_queues(&mut self) {
        while let Some(capture) = NativeShell::try_take_capture(&mut self.shell) {
            self.pending_captures.push_back(capture);
        }
        while let Some(outcome) = NativeShell::try_take_restore_outcome(&mut self.shell) {
            self.pending_outcomes.push_back(outcome);
        }
    }

    fn wait_bounded<T>(
        &mut self,
        row: &str,
        condition: &str,
        mut poll: impl FnMut(&mut ShellHarness) -> Option<T>,
    ) -> T {
        let started = Instant::now();
        let end = started + EVENT_DEADLINE;
        loop {
            let last_generation = self.wake.count();
            if let Some(value) = poll(self) {
                return value;
            }
            let now = Instant::now();
            if now >= end {
                let clipboard = self.clipboard_summary();
                let report = TimeoutReport {
                    row,
                    condition,
                    elapsed: started.elapsed(),
                    deadline: EVENT_DEADLINE,
                    clipboard: &clipboard,
                    pending_captures: self.pending_captures.len(),
                    pending_outcomes: self.pending_outcomes.len(),
                    wakes: self.wake.count(),
                };
                panic!("{}", report.message());
            }
            self.wake
                .wait_for_change(last_generation, end.saturating_duration_since(now));
        }
    }

    /// Reads a clipboard summary for diagnostics without panicking on a busy or
    /// failed fixture snapshot.
    fn clipboard_summary(&self) -> String {
        fixture_clipboard_summary(&self.fixture)
    }

    fn state_summary(&self) -> String {
        format!(
            "clipboard: {}; pending captures: {}, pending outcomes: {}, wakes: {}",
            self.clipboard_summary(),
            self.pending_captures.len(),
            self.pending_outcomes.len(),
            self.wake.count(),
        )
    }
}

/// One started clipboard adapter, its fixture, the queues already drained from
/// it and the recorded events of its threads.
pub(super) struct AdapterHarness<'a, M>
where
    M: ClipboardMonitorPort + Send + 'static,
{
    adapter: Option<ClipboardAdapter<M>>,
    wake: WakeHandle,
    fixture: Fixture,
    pending_captures: VecDeque<CapturedContent>,
    pending_outcomes: VecDeque<RestoreOutcome>,
    dispatch: tracing::Dispatch,
    events: Arc<Mutex<Vec<RecordedEvent>>>,
    _suite: &'a SuiteGuard,
}

impl<'a, M> AdapterHarness<'a, M>
where
    M: ClipboardMonitorPort + Send + 'static,
{
    pub(super) fn start(suite: &'a SuiteGuard, timings: Timings, port: M) -> Self {
        Self::start_with_ports(suite, timings, port, RawClipboard)
    }

    pub(super) fn start_with_writer<W>(
        suite: &'a SuiteGuard,
        timings: Timings,
        port: M,
        writer: W,
    ) -> Self
    where
        W: ClipboardWrite + Send + 'static,
    {
        Self::start_with_ports(suite, timings, port, writer)
    }

    fn start_with_ports<W>(suite: &'a SuiteGuard, timings: Timings, port: M, writer: W) -> Self
    where
        W: ClipboardWrite + Send + 'static,
    {
        let fixture = Fixture::new();
        let initial_sequence = fixture.sequence();
        let wake = WakeHandle::new();
        let wake_signal = wake.wake_signal();
        let budget = SharedSizeBudget::default();
        let (subscriber, events) = RecordingSubscriber::new();
        let dispatch = tracing::Dispatch::new(subscriber);
        let mut harness = Self {
            adapter: None,
            wake,
            fixture,
            pending_captures: VecDeque::new(),
            pending_outcomes: VecDeque::new(),
            dispatch,
            events,
            _suite: suite,
        };
        let started = tracing::dispatcher::with_default(&harness.dispatch, || {
            ClipboardAdapter::start_with(
                ClipboardStart {
                    wake: wake_signal,
                    budget,
                    timings,
                    initial_sequence,
                },
                port,
                OwnerPorts::new(Win32Observer, Win32TextDecoder, writer),
            )
        });
        match started {
            Ok(adapter) => harness.adapter = Some(adapter),
            Err(error) => {
                let state = harness.state_summary();
                panic!("failed to start clipboard adapter: {error}; {state}");
            }
        }
        harness
    }

    pub(super) fn set_blocks(&self, case: &str, blocks: &[(u32, Vec<u8>)]) {
        set_fixture_blocks(&self.fixture, case, blocks);
    }

    pub(super) fn write(&self, content: CapturedContent) -> Result<(), ShellError> {
        match &self.adapter {
            Some(adapter) => adapter.write(content),
            None => Err(ShellError::Stopped),
        }
    }

    pub(super) fn await_text_capture(
        &mut self,
        row: &str,
        expected_text: &str,
        expected_wakes: u64,
    ) -> CapturedContent {
        let started = Instant::now();
        let condition = format!("a text capture after {expected_wakes} wake(s)");
        let capture = self.wait_bounded(row, &condition, |harness| {
            harness.drain_queues();
            if harness.wake.count() < expected_wakes {
                return None;
            }
            harness.pending_captures.pop_front()
        });
        let wakes = self.wake.count();
        let kind = capture.kind();
        let display_text = capture.display_text();
        if wakes != expected_wakes || kind != Kind::Text || display_text != expected_text {
            let state = self.state_summary();
            panic!(
                "{row}: expected {condition} with exactly {expected_wakes} wake(s), Kind::Text and display text {expected_text:?} after {:.3}s (deadline {:.3}s); observed wakes: {wakes}, kind: {kind:?}, display text: {display_text:?}; {state}",
                started.elapsed().as_secs_f64(),
                EVENT_DEADLINE.as_secs_f64(),
            );
        }
        capture
    }

    pub(super) fn drop_adapter(&mut self) -> Duration {
        let Some(adapter) = self.adapter.take() else {
            return Duration::ZERO;
        };
        let started = Instant::now();
        tracing::dispatcher::with_default(&self.dispatch, || drop(adapter));
        started.elapsed()
    }

    pub(super) fn events(&self) -> Vec<RecordedEvent> {
        self.events
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
    }

    pub(super) fn state_summary(&self) -> String {
        format!(
            "clipboard: {}; pending captures: {}, pending outcomes: {}, wakes: {}",
            fixture_clipboard_summary(&self.fixture),
            self.pending_captures.len(),
            self.pending_outcomes.len(),
            self.wake.count(),
        )
    }

    fn drain_queues(&mut self) {
        if let Some(adapter) = self.adapter.as_mut() {
            while let Some(capture) = adapter.try_take_capture() {
                self.pending_captures.push_back(capture);
            }
            while let Some(outcome) = adapter.try_take_restore_outcome() {
                self.pending_outcomes.push_back(outcome);
            }
        }
    }

    fn wait_bounded<T>(
        &mut self,
        row: &str,
        condition: &str,
        mut poll: impl FnMut(&mut Self) -> Option<T>,
    ) -> T {
        let started = Instant::now();
        let end = started + EVENT_DEADLINE;
        loop {
            let last_generation = self.wake.count();
            if let Some(value) = poll(self) {
                return value;
            }
            let now = Instant::now();
            if now >= end {
                let clipboard = fixture_clipboard_summary(&self.fixture);
                let report = TimeoutReport {
                    row,
                    condition,
                    elapsed: started.elapsed(),
                    deadline: EVENT_DEADLINE,
                    clipboard: &clipboard,
                    pending_captures: self.pending_captures.len(),
                    pending_outcomes: self.pending_outcomes.len(),
                    wakes: self.wake.count(),
                };
                panic!("{}", report.message());
            }
            self.wake
                .wait_for_change(last_generation, end.saturating_duration_since(now));
        }
    }
}

impl<M> Drop for AdapterHarness<'_, M>
where
    M: ClipboardMonitorPort + Send + 'static,
{
    fn drop(&mut self) {
        let _ = panic::catch_unwind(AssertUnwindSafe(|| {
            let _ = self.drop_adapter();
        }));
    }
}

fn set_fixture_blocks(fixture: &Fixture, case: &str, blocks: &[(u32, Vec<u8>)]) {
    if let Err(error) = fixture.set_blocks(blocks) {
        let clipboard = fixture_clipboard_summary(fixture);
        panic!("{case}: could not set clipboard blocks: {error}; clipboard: {clipboard}");
    }
}

fn fixture_clipboard_summary(fixture: &Fixture) -> String {
    match panic::catch_unwind(AssertUnwindSafe(|| {
        fixture.snapshot("clipboard summary").summary()
    })) {
        Ok(summary) => summary,
        Err(_) => "clipboard snapshot unavailable".to_owned(),
    }
}

struct RecoveringMonitorShared {
    state: Mutex<RecoveringMonitorState>,
    changed: Condvar,
}

#[derive(Default)]
struct RecoveringMonitorState {
    create_count: usize,
    create_threads: Vec<(ThreadId, Option<String>)>,
    injected_errors: usize,
    normal_next_calls: usize,
    next_threads: Vec<(ThreadId, Option<String>)>,
    stop_calls: usize,
    first_monitor_claimed: bool,
}

impl RecoveringMonitorShared {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            state: Mutex::new(RecoveringMonitorState::default()),
            changed: Condvar::new(),
        })
    }

    fn lock(&self) -> MutexGuard<'_, RecoveringMonitorState> {
        self.state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    fn notify_all(&self) {
        self.changed.notify_all();
    }
}

fn current_thread_info() -> (ThreadId, Option<String>) {
    let thread = std::thread::current();
    (thread.id(), thread.name().map(str::to_owned))
}

/// Counts and thread identities observed by a recovering monitor port.
#[derive(Clone, Debug)]
pub(super) struct RecoveringMonitorSnapshot {
    pub(super) create_count: usize,
    pub(super) create_threads: Vec<(ThreadId, Option<String>)>,
    pub(super) injected_errors: usize,
    pub(super) normal_next_calls: usize,
    pub(super) next_threads: Vec<(ThreadId, Option<String>)>,
    pub(super) stop_calls: usize,
}

/// Shared observation handle for a recovering monitor port.
#[derive(Clone)]
pub(super) struct RecoveringMonitorHandle {
    shared: Arc<RecoveringMonitorShared>,
}

impl RecoveringMonitorHandle {
    pub(super) fn wait_until_recovered(&self, timeout: Duration) -> bool {
        let deadline = Instant::now() + timeout;
        let mut state = self.shared.lock();
        loop {
            if state.injected_errors == 1 && state.create_count >= 2 && state.normal_next_calls >= 1
            {
                return true;
            }
            let now = Instant::now();
            if now >= deadline {
                return false;
            }
            let remaining = deadline.saturating_duration_since(now);
            let (next, _) = self
                .shared
                .changed
                .wait_timeout(state, remaining)
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            state = next;
        }
    }

    pub(super) fn snapshot(&self) -> RecoveringMonitorSnapshot {
        let state = self.shared.lock();
        RecoveringMonitorSnapshot {
            create_count: state.create_count,
            create_threads: state.create_threads.clone(),
            injected_errors: state.injected_errors,
            normal_next_calls: state.normal_next_calls,
            next_threads: state.next_threads.clone(),
            stop_calls: state.stop_calls,
        }
    }

    pub(super) fn summary(&self) -> String {
        let snapshot = self.snapshot();
        format!(
            "monitor creates: {} {:?}, injected errors: {}, normal next calls: {}, next threads: {:?}, stop calls: {}",
            snapshot.create_count,
            snapshot.create_threads,
            snapshot.injected_errors,
            snapshot.normal_next_calls,
            snapshot.next_threads,
            snapshot.stop_calls,
        )
    }
}

/// Real monitor port that injects one monitor loss before delegating recovery
/// to fresh Win32 monitors created on the calling thread.
pub(super) struct RecoveringMonitorPort {
    shared: Arc<RecoveringMonitorShared>,
}

impl RecoveringMonitorPort {
    pub(super) fn new() -> Self {
        Self {
            shared: RecoveringMonitorShared::new(),
        }
    }

    pub(super) fn handle(&self) -> RecoveringMonitorHandle {
        RecoveringMonitorHandle {
            shared: Arc::clone(&self.shared),
        }
    }
}

impl ClipboardMonitorPort for RecoveringMonitorPort {
    type Monitor = RecoveringMonitor;

    fn create(&mut self) -> Result<RecoveringMonitor, String> {
        let thread = current_thread_info();
        {
            let mut state = self.shared.lock();
            state.create_count += 1;
            state.create_threads.push(thread);
            self.shared.notify_all();
        }
        let mut real_port = Win32MonitorPort;
        let inner = real_port.create()?;
        let inject_first = {
            let mut state = self.shared.lock();
            let inject = !state.first_monitor_claimed;
            state.first_monitor_claimed = true;
            self.shared.notify_all();
            inject
        };
        Ok(RecoveringMonitor {
            inner,
            shared: Arc::clone(&self.shared),
            inject_first,
            injected: false,
        })
    }
}

pub(crate) struct RecoveringMonitor {
    inner: Win32Monitor,
    shared: Arc<RecoveringMonitorShared>,
    inject_first: bool,
    injected: bool,
}

impl ClipboardMonitor for RecoveringMonitor {
    type Stop = RecoveringMonitorStop;

    fn stop_handle(&self) -> RecoveringMonitorStop {
        RecoveringMonitorStop {
            inner: ClipboardMonitor::stop_handle(&self.inner),
            shared: Arc::clone(&self.shared),
        }
    }

    fn next(&mut self) -> Result<MonitorSignal, String> {
        let thread = current_thread_info();
        if self.inject_first && !self.injected {
            self.injected = true;
            {
                let mut state = self.shared.lock();
                state.injected_errors += 1;
                state.next_threads.push(thread);
                self.shared.notify_all();
            }
            return Err("injected monitor loss".to_owned());
        }
        {
            let mut state = self.shared.lock();
            state.normal_next_calls += 1;
            state.next_threads.push(thread);
            self.shared.notify_all();
        }
        ClipboardMonitor::next(&mut self.inner)
    }
}

pub(crate) struct RecoveringMonitorStop {
    inner: Win32MonitorStop,
    shared: Arc<RecoveringMonitorShared>,
}

impl MonitorStop for RecoveringMonitorStop {
    fn stop(self) {
        {
            let mut state = self.shared.lock();
            state.stop_calls += 1;
            self.shared.notify_all();
        }
        MonitorStop::stop(self.inner);
    }
}

struct BlockingWriterShared {
    state: Mutex<BlockingWriterState>,
    changed: Condvar,
}

#[derive(Default)]
struct BlockingWriterState {
    blocked: bool,
    open: bool,
    finished: bool,
}

impl BlockingWriterShared {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            state: Mutex::new(BlockingWriterState::default()),
            changed: Condvar::new(),
        })
    }

    fn lock(&self) -> MutexGuard<'_, BlockingWriterState> {
        self.state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    fn wait_until(&self, timeout: Duration, ready: impl Fn(&BlockingWriterState) -> bool) -> bool {
        let deadline = Instant::now() + timeout;
        let mut state = self.lock();
        loop {
            if ready(&state) {
                return true;
            }
            let now = Instant::now();
            if now >= deadline {
                return false;
            }
            let remaining = deadline.saturating_duration_since(now);
            let (next, _) = self
                .changed
                .wait_timeout(state, remaining)
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            state = next;
        }
    }
}

/// Real clipboard writer whose first set waits until the test opens its gate.
pub(super) struct BlockingWriter {
    inner: RawClipboard,
    shared: Arc<BlockingWriterShared>,
}

impl BlockingWriter {
    pub(super) fn new() -> (Self, BlockingWriterHandle) {
        let shared = BlockingWriterShared::new();
        (
            Self {
                inner: RawClipboard,
                shared: Arc::clone(&shared),
            },
            BlockingWriterHandle { shared },
        )
    }

    fn wait_for_gate(&self) {
        let mut state = self.shared.lock();
        state.blocked = true;
        self.shared.changed.notify_all();
        while !state.open {
            state = self
                .shared
                .changed
                .wait(state)
                .unwrap_or_else(|poisoned| poisoned.into_inner());
        }
    }
}

impl ClipboardWrite for BlockingWriter {
    fn open(&mut self) -> bool {
        ClipboardWrite::open(&mut self.inner)
    }

    fn empty(&mut self) -> bool {
        ClipboardWrite::empty(&mut self.inner)
    }

    fn set(&mut self, format_id: u32, bytes: &[u8]) -> bool {
        self.wait_for_gate();
        ClipboardWrite::set(&mut self.inner, format_id, bytes)
    }

    fn sequence(&mut self) -> Sequence {
        ClipboardWrite::sequence(&mut self.inner)
    }

    fn close(&mut self) -> bool {
        ClipboardWrite::close(&mut self.inner)
    }
}

impl Drop for BlockingWriter {
    fn drop(&mut self) {
        let mut state = self.shared.lock();
        state.finished = true;
        self.shared.changed.notify_all();
    }
}

/// Shared gate control for a [`BlockingWriter`].
#[derive(Clone)]
pub(super) struct BlockingWriterHandle {
    shared: Arc<BlockingWriterShared>,
}

impl BlockingWriterHandle {
    pub(super) fn wait_until_blocked(&self, timeout: Duration) -> bool {
        self.shared.wait_until(timeout, |state| state.blocked)
    }

    pub(super) fn release(&self) {
        let mut state = self.shared.lock();
        state.open = true;
        self.shared.changed.notify_all();
    }

    pub(super) fn wait_until_finished(&self, timeout: Duration) -> bool {
        self.shared.wait_until(timeout, |state| state.finished)
    }

    pub(super) fn summary(&self) -> String {
        let state = self.shared.lock();
        format!(
            "writer blocked: {}, open: {}, finished: {}",
            state.blocked, state.open, state.finished
        )
    }
}

impl Drop for BlockingWriterHandle {
    fn drop(&mut self) {
        self.release();
    }
}

impl Drop for ShellHarness {
    fn drop(&mut self) {
        let _ = panic::catch_unwind(AssertUnwindSafe(|| self.shutdown()));
    }
}
