//! Shell harness, wake signal and bounded waits for real clipboard tests.

use std::collections::VecDeque;
use std::panic::{self, AssertUnwindSafe};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::thread::ThreadId;
use std::time::{Duration, Instant};

use rappel_core::{
    CapturedContent, Kind, NativeShell, RestoreOutcome, ShellError, SizeBudget, WakeSignal,
};
use tracing::Level;

use crate::WindowsShell;

use super::super::budget::SharedSizeBudget;
use super::super::clock::wait_until;
use super::super::echo::Sequence;
use super::super::owner::ClipboardObserver;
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
        let generation = wait_until(
            &self.state.1,
            self.lock(),
            deadline,
            Instant::now,
            |generation| *generation != last_generation,
        );
        *generation != last_generation
    }
}

/// One event captured by the local recording subscriber.
#[derive(Clone, Debug)]
pub(super) struct RecordedEvent {
    pub(super) level: tracing::Level,
    pub(super) message: String,
    pub(super) fields: Vec<(String, String)>,
}

struct EventLog {
    events: Mutex<Vec<RecordedEvent>>,
    changed: Condvar,
}

impl EventLog {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            events: Mutex::new(Vec::new()),
            changed: Condvar::new(),
        })
    }

    fn lock(&self) -> MutexGuard<'_, Vec<RecordedEvent>> {
        self.events
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    fn push(&self, event: RecordedEvent) {
        self.lock().push(event);
        self.changed.notify_all();
    }

    fn snapshot(&self) -> Vec<RecordedEvent> {
        self.lock().clone()
    }
}

struct RecordingSubscriber {
    events: Arc<EventLog>,
}

impl RecordingSubscriber {
    fn new() -> (Self, Arc<EventLog>) {
        let events = EventLog::new();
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
        self.events.push(RecordedEvent {
            level,
            message: visitor.message,
            fields: visitor.fields,
        });
    }

    fn enter(&self, _span: &tracing::span::Id) {}

    fn exit(&self, _span: &tracing::span::Id) {}
}

/// The source a harness drains captures and restore outcomes from.
trait CaptureFeed {
    fn take_capture(&mut self) -> Option<CapturedContent>;
    fn take_outcome(&mut self) -> Option<RestoreOutcome>;
}

impl CaptureFeed for WindowsShell {
    fn take_capture(&mut self) -> Option<CapturedContent> {
        NativeShell::try_take_capture(self)
    }

    fn take_outcome(&mut self) -> Option<RestoreOutcome> {
        NativeShell::try_take_restore_outcome(self)
    }
}

impl<M> CaptureFeed for ClipboardAdapter<M>
where
    M: ClipboardMonitorPort + Send + 'static,
{
    fn take_capture(&mut self) -> Option<CapturedContent> {
        self.try_take_capture()
    }

    fn take_outcome(&mut self) -> Option<RestoreOutcome> {
        self.try_take_restore_outcome()
    }
}

/// Shared fixture, wake handle and drained event queues for a started harness.
struct HarnessCore<S> {
    source: Option<S>,
    wake: WakeHandle,
    fixture: Fixture,
    pending_captures: VecDeque<CapturedContent>,
    pending_outcomes: VecDeque<RestoreOutcome>,
}

impl<S: CaptureFeed> HarnessCore<S> {
    fn new(source: S, wake: WakeHandle, fixture: Fixture) -> Self {
        Self {
            source: Some(source),
            wake,
            fixture,
            pending_captures: VecDeque::new(),
            pending_outcomes: VecDeque::new(),
        }
    }

    fn wake_signal(&self) -> WakeSignal {
        self.wake.wake_signal()
    }

    fn source(&self) -> Option<&S> {
        self.source.as_ref()
    }

    fn source_mut(&mut self) -> &mut S {
        self.source.as_mut().expect("harness source is absent")
    }

    fn take_source(&mut self) -> Option<S> {
        self.source.take()
    }

    fn set_blocks(&self, case: &str, blocks: &[(u32, Vec<u8>)]) {
        set_fixture_blocks(&self.fixture, case, blocks);
    }

    fn set_items(&self, case: &str, items: &[FixtureItem]) {
        if let Err(error) = self.fixture.try_set_items(items) {
            let clipboard = self.clipboard_summary();
            panic!("{case}: could not set clipboard items: {error}; clipboard: {clipboard}");
        }
    }

    fn await_capture(&mut self, row: &str) -> CapturedContent {
        if let Some(capture) = self.pending_captures.pop_front() {
            return capture;
        }
        self.wait_bounded(row, "a clipboard capture", |harness| {
            harness.drain_queues();
            harness.pending_captures.pop_front()
        })
    }

    fn await_text_capture(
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
                "{row}: expected {condition} with exactly {expected_wakes} wake(s), Kind::Text and {} display text bytes after {:.3}s (deadline {:.3}s); observed wakes: {wakes}, kind: {kind:?}, display text {} bytes; {state}",
                expected_text.len(),
                started.elapsed().as_secs_f64(),
                EVENT_DEADLINE.as_secs_f64(),
                display_text.len(),
            );
        }
        capture
    }

    fn await_wakes(&mut self, row: &str, expected_wakes: u64) {
        let started = Instant::now();
        let condition = format!("at least {expected_wakes} clipboard wake(s)");
        let wakes = self.wait_bounded(row, &condition, |harness| {
            let wakes = harness.wake.count();
            (wakes >= expected_wakes).then_some(wakes)
        });
        if wakes != expected_wakes {
            let state = self.state_summary();
            panic!(
                "{row}: expected exactly {expected_wakes} wake(s) after {:.3}s (deadline {:.3}s); observed wakes: {wakes}; {state}",
                started.elapsed().as_secs_f64(),
                EVENT_DEADLINE.as_secs_f64(),
            );
        }
    }

    fn assert_quiet(&mut self, row: &str, expected_wakes: u64) {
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

    fn await_restore_outcome(&mut self, row: &str) -> RestoreOutcome {
        if let Some(outcome) = self.pending_outcomes.pop_front() {
            return outcome;
        }
        self.wait_bounded(row, "a restore outcome", |harness| {
            harness.drain_queues();
            harness.pending_outcomes.pop_front()
        })
    }

    fn drain_queues(&mut self) {
        let Some(source) = self.source.as_mut() else {
            return;
        };
        while let Some(capture) = source.take_capture() {
            self.pending_captures.push_back(capture);
        }
        while let Some(outcome) = source.take_outcome() {
            self.pending_outcomes.push_back(outcome);
        }
    }

    fn wait_bounded<T>(
        &mut self,
        row: &str,
        condition: &str,
        mut poll: impl FnMut(&mut HarnessCore<S>) -> Option<T>,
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

    fn clipboard_summary(&self) -> String {
        fixture_clipboard_summary(&self.fixture)
    }

    fn state_summary(&self) -> String {
        harness_state_summary(
            &self.fixture,
            self.pending_captures.len(),
            self.pending_outcomes.len(),
            &self.wake,
        )
    }
}

/// One started shell, its fixture, the queues already drained from it, the
/// recorded events of its threads and the suite lock held until the harness
/// drops.
pub(super) struct ShellHarness {
    core: HarnessCore<WindowsShell>,
    dispatch: tracing::Dispatch,
    events: Arc<EventLog>,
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
        let (subscriber, events) = RecordingSubscriber::new();
        let dispatch = tracing::Dispatch::new(subscriber);
        let mut harness = Self {
            core: HarnessCore::new(WindowsShell::new(), WakeHandle::new(), fixture),
            dispatch,
            events,
            _suite: suite,
        };
        let wake_signal = harness.core.wake_signal();
        if let Err(error) = harness.start_shell(wake_signal, size_budget) {
            let state = harness.core.state_summary();
            panic!("{context}: {error}; {state}");
        }
        harness
    }

    fn start_shell(
        &mut self,
        wake_signal: WakeSignal,
        size_budget: SizeBudget,
    ) -> Result<(), ShellError> {
        tracing::dispatcher::with_default(&self.dispatch, || {
            NativeShell::start(self.core.source_mut(), wake_signal, size_budget)
        })
    }

    pub(super) fn fixture(&self) -> &Fixture {
        &self.core.fixture
    }

    /// Replaces the size budget the next capture reads.
    pub(super) fn set_size_budget(&self, size_budget: SizeBudget) {
        NativeShell::set_size_budget(self.shell(), size_budget);
    }

    /// Replaces the clipboard content with a case's raw blocks and reports the
    /// case and clipboard state on failure.
    pub(super) fn set_blocks(&self, case: &str, blocks: &[(u32, Vec<u8>)]) {
        self.core.set_blocks(case, blocks);
    }

    /// Replaces the clipboard content with a case's items and reports the case
    /// and clipboard state on failure.
    pub(super) fn set_items(&self, case: &str, items: &[FixtureItem]) {
        self.core.set_items(case, items);
    }

    /// Queues a write through the public shell interface.
    pub(super) fn write(&self, content: CapturedContent) -> Result<(), ShellError> {
        NativeShell::write(self.shell(), content)
    }

    /// Drains one capture, waiting no longer than the event deadline.
    pub(super) fn await_capture(&mut self, row: &str) -> CapturedContent {
        self.core.await_capture(row)
    }

    /// Waits for the expected wake and one text capture, asserting its exact
    /// display text.
    pub(super) fn await_text_capture(
        &mut self,
        row: &str,
        expected_text: &str,
        expected_wakes: u64,
    ) -> CapturedContent {
        self.core
            .await_text_capture(row, expected_text, expected_wakes)
    }

    /// Waits for the clipboard wake count and asserts it is exactly
    /// `expected_wakes`.
    pub(super) fn await_wakes(&mut self, row: &str, expected_wakes: u64) {
        self.core.await_wakes(row, expected_wakes);
    }

    /// Asserts no capture, restore outcome or wake arrives during the quiet
    /// period.
    pub(super) fn assert_quiet(&mut self, row: &str, expected_wakes: u64) {
        self.core.assert_quiet(row, expected_wakes);
    }

    /// Drains one restore outcome, waiting no longer than the event deadline.
    pub(super) fn await_restore_outcome(&mut self, row: &str) -> RestoreOutcome {
        self.core.await_restore_outcome(row)
    }

    /// Stops the clipboard threads; repeated calls are harmless.
    pub(super) fn shutdown(&mut self) {
        tracing::dispatcher::with_default(&self.dispatch, || {
            NativeShell::shutdown(self.core.source_mut());
        });
    }

    /// Starts the shell again on the same wake handle after a shutdown.
    pub(super) fn restart(&mut self, row: &str, size_budget: SizeBudget) {
        let wake_signal = self.core.wake_signal();
        if let Err(error) = self.start_shell(wake_signal, size_budget) {
            let state = self.core.state_summary();
            panic!("{row}: failed to restart the Windows shell: {error}; {state}");
        }
    }

    /// Stops the clipboard threads and asserts shutdown returns within the
    /// bound for the production default shutdown limit.
    pub(super) fn shutdown_within_deadline(&mut self, row: &str) {
        let started = Instant::now();
        self.shutdown();
        let elapsed = started.elapsed();
        if elapsed > SHUTDOWN_DEADLINE {
            let state = self.core.state_summary();
            panic!(
                "{row}: shutdown took {:.3}s, exceeding the {:.3}s deadline; {state}",
                elapsed.as_secs_f64(),
                SHUTDOWN_DEADLINE.as_secs_f64(),
            );
        }
    }

    pub(super) fn events(&self) -> Vec<RecordedEvent> {
        self.events.snapshot()
    }

    pub(super) fn state_summary(&self) -> String {
        self.core.state_summary()
    }

    fn shell(&self) -> &WindowsShell {
        self.core.source().expect("Windows shell is absent")
    }
}

/// One started clipboard adapter, its fixture, the queues already drained from
/// it and the recorded events of its threads.
pub(super) struct AdapterHarness<'a, M>
where
    M: ClipboardMonitorPort + Send + 'static,
{
    core: HarnessCore<ClipboardAdapter<M>>,
    dispatch: tracing::Dispatch,
    events: Arc<EventLog>,
    _suite: &'a SuiteGuard,
}

impl<'a, M> AdapterHarness<'a, M>
where
    M: ClipboardMonitorPort + Send + 'static,
{
    pub(super) fn start(case: &str, suite: &'a SuiteGuard, timings: Timings, port: M) -> Self {
        Self::start_with_ports(case, suite, timings, port, Win32Observer, RawClipboard)
    }

    pub(super) fn start_with_writer<W>(
        case: &str,
        suite: &'a SuiteGuard,
        timings: Timings,
        port: M,
        writer: W,
    ) -> Self
    where
        W: ClipboardWrite + Send + 'static,
    {
        Self::start_with_ports(case, suite, timings, port, Win32Observer, writer)
    }

    pub(super) fn start_with_observer<O>(
        case: &str,
        suite: &'a SuiteGuard,
        timings: Timings,
        port: M,
        observer: O,
    ) -> Self
    where
        O: ClipboardObserver + Send + 'static,
    {
        Self::start_with_ports(case, suite, timings, port, observer, RawClipboard)
    }

    fn start_with_ports<O, W>(
        case: &str,
        suite: &'a SuiteGuard,
        timings: Timings,
        port: M,
        observer: O,
        writer: W,
    ) -> Self
    where
        O: ClipboardObserver + Send + 'static,
        W: ClipboardWrite + Send + 'static,
    {
        let fixture = Fixture::new();
        let initial_sequence = fixture.sequence();
        let wake = WakeHandle::new();
        let wake_signal = wake.wake_signal();
        let budget = SharedSizeBudget::default();
        let (subscriber, events) = RecordingSubscriber::new();
        let dispatch = tracing::Dispatch::new(subscriber);
        let started = tracing::dispatcher::with_default(&dispatch, || {
            ClipboardAdapter::start_with(
                ClipboardStart {
                    wake: wake_signal,
                    budget,
                    timings,
                    initial_sequence,
                },
                port,
                OwnerPorts::new(observer, Win32TextDecoder, writer),
            )
        });
        let adapter = match started {
            Ok(adapter) => adapter,
            Err(error) => {
                let state = harness_state_summary(&fixture, 0, 0, &wake);
                panic!("{case}: failed to start clipboard adapter: {error}; {state}");
            }
        };
        Self {
            core: HarnessCore::new(adapter, wake, fixture),
            dispatch,
            events,
            _suite: suite,
        }
    }

    pub(super) fn set_blocks(&self, case: &str, blocks: &[(u32, Vec<u8>)]) {
        self.core.set_blocks(case, blocks);
    }

    pub(super) fn set_items(&self, case: &str, items: &[FixtureItem]) {
        self.core.set_items(case, items);
    }

    pub(super) fn fixture(&self) -> &Fixture {
        &self.core.fixture
    }

    pub(super) fn write(&self, content: CapturedContent) -> Result<(), ShellError> {
        match self.core.source() {
            Some(adapter) => adapter.write(content),
            None => Err(ShellError::Stopped),
        }
    }

    pub(super) fn await_capture(&mut self, row: &str) -> CapturedContent {
        self.core.await_capture(row)
    }

    pub(super) fn await_text_capture(
        &mut self,
        row: &str,
        expected_text: &str,
        expected_wakes: u64,
    ) -> CapturedContent {
        self.core
            .await_text_capture(row, expected_text, expected_wakes)
    }

    pub(super) fn await_wakes(&mut self, row: &str, expected_wakes: u64) {
        self.core.await_wakes(row, expected_wakes);
    }

    pub(super) fn assert_quiet(&mut self, row: &str, expected_wakes: u64) {
        self.core.assert_quiet(row, expected_wakes);
    }

    pub(super) fn await_restore_outcome(&mut self, row: &str) -> RestoreOutcome {
        self.core.await_restore_outcome(row)
    }

    pub(super) fn drop_adapter(&mut self) -> Duration {
        let Some(adapter) = self.core.take_source() else {
            return Duration::ZERO;
        };
        let started = Instant::now();
        tracing::dispatcher::with_default(&self.dispatch, || drop(adapter));
        started.elapsed()
    }

    pub(super) fn events(&self) -> Vec<RecordedEvent> {
        self.events.snapshot()
    }

    pub(super) fn await_events(
        &self,
        row: &str,
        condition: &str,
        ready: impl Fn(&[RecordedEvent]) -> bool,
    ) -> Vec<RecordedEvent> {
        let started = Instant::now();
        let deadline = started + EVENT_DEADLINE;
        let events = wait_until(
            &self.events.changed,
            self.events.lock(),
            deadline,
            Instant::now,
            |events| ready(events),
        )
        .clone();
        if !ready(&events) {
            let elapsed = started.elapsed();
            let state = self.state_summary();
            panic!(
                "{row}: timed out after {:.3}s waiting for {condition} (deadline {:.3}s); {state}; events: [{}]",
                elapsed.as_secs_f64(),
                EVENT_DEADLINE.as_secs_f64(),
                describe_events(&events, None),
            );
        }
        events
    }

    pub(super) fn state_summary(&self) -> String {
        self.core.state_summary()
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

fn harness_state_summary(
    fixture: &Fixture,
    pending_captures: usize,
    pending_outcomes: usize,
    wake: &WakeHandle,
) -> String {
    format!(
        "clipboard: {}; pending captures: {pending_captures}, pending outcomes: {pending_outcomes}, wakes: {}",
        fixture_clipboard_summary(fixture),
        wake.count(),
    )
}

struct RecoveringMonitorShared {
    state: Mutex<RecoveringMonitorState>,
    changed: Condvar,
}

#[derive(Default)]
struct RecoveringMonitorState {
    snapshot: RecoveringMonitorSnapshot,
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

/// Counts and thread identities observed by a recovering monitor port.
#[derive(Clone, Debug, Default)]
pub(super) struct RecoveringMonitorSnapshot {
    pub(super) create_count: usize,
    pub(super) create_threads: Vec<(ThreadId, Option<String>)>,
    pub(super) injected_errors: usize,
    pub(super) normal_next_calls: usize,
    pub(super) stop_calls: usize,
}

fn recovered(snapshot: &RecoveringMonitorSnapshot) -> bool {
    snapshot.injected_errors == 1 && snapshot.create_count >= 2 && snapshot.normal_next_calls >= 1
}

/// Shared observation handle for a recovering monitor port.
#[derive(Clone)]
pub(super) struct RecoveringMonitorHandle {
    shared: Arc<RecoveringMonitorShared>,
}

impl RecoveringMonitorHandle {
    pub(super) fn wait_until_recovered(&self, timeout: Duration) -> bool {
        let deadline = Instant::now() + timeout;
        let state = wait_until(
            &self.shared.changed,
            self.shared.lock(),
            deadline,
            Instant::now,
            |state| recovered(&state.snapshot),
        );
        recovered(&state.snapshot)
    }

    pub(super) fn snapshot(&self) -> RecoveringMonitorSnapshot {
        self.shared.lock().snapshot.clone()
    }

    pub(super) fn summary(&self) -> String {
        let snapshot = self.snapshot();
        format!(
            "monitor creates: {} {:?}, injected errors: {}, normal next calls: {}, stop calls: {}",
            snapshot.create_count,
            snapshot.create_threads,
            snapshot.injected_errors,
            snapshot.normal_next_calls,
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
        let mut real_port = Win32MonitorPort;
        let inner = real_port.create()?;
        let thread = std::thread::current();
        let thread = (thread.id(), thread.name().map(str::to_owned));
        let inject_first = {
            let mut state = self.shared.lock();
            state.snapshot.create_count += 1;
            state.snapshot.create_threads.push(thread);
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
        if self.inject_first && !self.injected {
            self.injected = true;
            {
                let mut state = self.shared.lock();
                state.snapshot.injected_errors += 1;
                self.shared.notify_all();
            }
            return Err("injected monitor loss".to_owned());
        }
        {
            let mut state = self.shared.lock();
            state.snapshot.normal_next_calls += 1;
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
            state.snapshot.stop_calls += 1;
            self.shared.notify_all();
        }
        MonitorStop::stop(self.inner);
    }
}

struct TriggerMonitorShared {
    state: Mutex<TriggerMonitorState>,
    changed: Condvar,
}

#[derive(Default)]
struct TriggerMonitorState {
    queued: usize,
    stopped: bool,
    delivered: usize,
    waits: usize,
    stop_calls: usize,
}

impl TriggerMonitorShared {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            state: Mutex::new(TriggerMonitorState::default()),
            changed: Condvar::new(),
        })
    }

    fn lock(&self) -> MutexGuard<'_, TriggerMonitorState> {
        self.state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }
}

/// Deterministic monitor port driven by a [`TriggerMonitorHandle`].
pub(super) struct TriggerMonitorPort {
    shared: Arc<TriggerMonitorShared>,
}

impl TriggerMonitorPort {
    pub(super) fn new() -> (Self, TriggerMonitorHandle) {
        let shared = TriggerMonitorShared::new();
        (
            Self {
                shared: Arc::clone(&shared),
            },
            TriggerMonitorHandle { shared },
        )
    }
}

impl ClipboardMonitorPort for TriggerMonitorPort {
    type Monitor = TriggerMonitor;

    fn create(&mut self) -> Result<TriggerMonitor, String> {
        Ok(TriggerMonitor {
            shared: Arc::clone(&self.shared),
        })
    }
}

/// Shared trigger control for a [`TriggerMonitorPort`].
pub(super) struct TriggerMonitorHandle {
    shared: Arc<TriggerMonitorShared>,
}

impl TriggerMonitorHandle {
    pub(super) fn trigger_changed(&self) {
        let mut state = self.shared.lock();
        state.queued = state.queued.saturating_add(1);
        self.shared.changed.notify_all();
    }

    pub(super) fn summary(&self) -> String {
        let state = self.shared.lock();
        format!(
            "trigger monitor queued: {}, stopped: {}, delivered: {}, waits: {}, stop calls: {}",
            state.queued, state.stopped, state.delivered, state.waits, state.stop_calls,
        )
    }
}

pub(crate) struct TriggerMonitor {
    shared: Arc<TriggerMonitorShared>,
}

impl ClipboardMonitor for TriggerMonitor {
    type Stop = TriggerMonitorStop;

    fn stop_handle(&self) -> TriggerMonitorStop {
        TriggerMonitorStop {
            shared: Arc::clone(&self.shared),
        }
    }

    fn next(&mut self) -> Result<MonitorSignal, String> {
        let mut state = self.shared.lock();
        state.waits += 1;
        loop {
            if state.stopped {
                return Ok(MonitorSignal::Stopped);
            }
            if state.queued > 0 {
                state.queued -= 1;
                state.delivered += 1;
                return Ok(MonitorSignal::Changed);
            }
            state = self
                .shared
                .changed
                .wait(state)
                .unwrap_or_else(|poisoned| poisoned.into_inner());
        }
    }
}

pub(crate) struct TriggerMonitorStop {
    shared: Arc<TriggerMonitorShared>,
}

impl MonitorStop for TriggerMonitorStop {
    fn stop(self) {
        let mut state = self.shared.lock();
        state.stop_calls += 1;
        state.stopped = true;
        self.shared.changed.notify_all();
    }
}

struct BlockingObserverShared {
    state: Mutex<BlockingObserverState>,
    changed: Condvar,
}

#[derive(Default)]
struct BlockingObserverState {
    blocked: bool,
    open: bool,
}

impl BlockingObserverShared {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            state: Mutex::new(BlockingObserverState::default()),
            changed: Condvar::new(),
        })
    }

    fn lock(&self) -> MutexGuard<'_, BlockingObserverState> {
        self.state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    fn wait_until(
        &self,
        timeout: Duration,
        ready: impl Fn(&BlockingObserverState) -> bool,
    ) -> bool {
        let deadline = Instant::now() + timeout;
        let state = wait_until(
            &self.changed,
            self.lock(),
            deadline,
            Instant::now,
            |state| ready(state),
        );
        ready(&state)
    }
}

/// Real clipboard observer whose first open waits until the test opens its gate.
pub(super) struct BlockingObserver {
    inner: Win32Observer,
    shared: Arc<BlockingObserverShared>,
}

impl BlockingObserver {
    pub(super) fn new() -> (Self, BlockingObserverHandle) {
        let shared = BlockingObserverShared::new();
        (
            Self {
                inner: Win32Observer,
                shared: Arc::clone(&shared),
            },
            BlockingObserverHandle { shared },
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

impl ClipboardObserver for BlockingObserver {
    type Source = <Win32Observer as ClipboardObserver>::Source;

    fn open(&mut self) -> Option<Self::Source> {
        self.wait_for_gate();
        self.inner.open()
    }
}

/// Shared gate control for a [`BlockingObserver`].
#[derive(Clone)]
pub(super) struct BlockingObserverHandle {
    shared: Arc<BlockingObserverShared>,
}

impl BlockingObserverHandle {
    pub(super) fn wait_until_blocked(&self, timeout: Duration) -> bool {
        self.shared.wait_until(timeout, |state| state.blocked)
    }

    pub(super) fn release(&self) {
        let mut state = self.shared.lock();
        state.open = true;
        self.shared.changed.notify_all();
    }
}

impl Drop for BlockingObserverHandle {
    fn drop(&mut self) {
        self.release();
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
        let state = wait_until(
            &self.changed,
            self.lock(),
            deadline,
            Instant::now,
            |state| ready(state),
        );
        ready(&state)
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

/// Which format writes a [`FailingWriter`] refuses.
#[derive(Clone, Copy)]
enum FailingFormat {
    One(u32),
    All,
}

/// Real clipboard writer that refuses selected format writes and delegates
/// every other operation to the raw clipboard.
pub(super) struct FailingWriter {
    inner: RawClipboard,
    failing: FailingFormat,
}

impl FailingWriter {
    pub(super) fn failing_one(format_id: u32) -> Self {
        Self {
            inner: RawClipboard,
            failing: FailingFormat::One(format_id),
        }
    }

    pub(super) fn failing_all() -> Self {
        Self {
            inner: RawClipboard,
            failing: FailingFormat::All,
        }
    }
}

impl ClipboardWrite for FailingWriter {
    fn open(&mut self) -> bool {
        ClipboardWrite::open(&mut self.inner)
    }

    fn empty(&mut self) -> bool {
        ClipboardWrite::empty(&mut self.inner)
    }

    fn set(&mut self, format_id: u32, bytes: &[u8]) -> bool {
        let fails = match self.failing {
            FailingFormat::One(failed) => format_id == failed,
            FailingFormat::All => true,
        };
        if fails {
            return false;
        }
        ClipboardWrite::set(&mut self.inner, format_id, bytes)
    }

    fn sequence(&mut self) -> Sequence {
        ClipboardWrite::sequence(&mut self.inner)
    }

    fn close(&mut self) -> bool {
        ClipboardWrite::close(&mut self.inner)
    }
}

impl Drop for ShellHarness {
    fn drop(&mut self) {
        let _ = panic::catch_unwind(AssertUnwindSafe(|| self.shutdown()));
    }
}

fn events_contain_payload(events: &[RecordedEvent], payloads: &[&str]) -> bool {
    events.iter().any(|event| {
        payloads.iter().any(|payload| {
            !payload.is_empty()
                && (event.message.contains(payload)
                    || event
                        .fields
                        .iter()
                        .any(|(name, value)| name.contains(payload) || value.contains(payload)))
        })
    })
}

pub(super) fn assert_single_error_event(
    case: &str,
    events: &[RecordedEvent],
    expected_message: &str,
    payload: &str,
    context: &str,
) {
    if events.len() != 1
        || events[0].level != Level::ERROR
        || events[0].message != expected_message
        || !events[0].fields.is_empty()
        || events_contain_payload(events, &[payload])
    {
        panic!(
            "{case}: expected exactly one content-free ERROR event with message {expected_message:?}; {context}; events: [{}]",
            describe_events(events, Some(expected_message)),
        );
    }
}

const RESTORE_WRITE_FAILURE_MESSAGE: &str = "clipboard restore could not write a clipboard format";

pub(super) fn assert_restore_write_failure_events(
    case: &str,
    events: &[RecordedEvent],
    expected_format_ids: &[u32],
    payloads: &[&str],
    context: &str,
) {
    let events_match = events
        .iter()
        .zip(expected_format_ids)
        .all(|(event, format_id)| {
            event.level == Level::ERROR
                && event.message == RESTORE_WRITE_FAILURE_MESSAGE
                && event.fields.len() == 1
                && event.fields[0].0 == "format_id"
                && event.fields[0].1 == format_id.to_string()
        });
    if events.len() != expected_format_ids.len() || !events_match {
        panic!(
            "{case}: expected exactly {} ERROR event(s) with message {RESTORE_WRITE_FAILURE_MESSAGE:?} and format ids {expected_format_ids:?}; {context}; events: [{}]",
            expected_format_ids.len(),
            describe_events(events, Some(RESTORE_WRITE_FAILURE_MESSAGE)),
        );
    }
    if events_contain_payload(events, payloads) {
        panic!(
            "{case}: expected content-free restore failure events without payload text; {context}; events: [{}]",
            describe_events(events, Some(RESTORE_WRITE_FAILURE_MESSAGE)),
        );
    }
}

pub(super) fn describe_events(events: &[RecordedEvent], expected_message: Option<&str>) -> String {
    events
        .iter()
        .map(|event| describe_event(event, expected_message))
        .collect::<Vec<_>>()
        .join("; ")
}

pub(super) fn describe_event(event: &RecordedEvent, expected_message: Option<&str>) -> String {
    let message = match expected_message {
        Some(expected) if event.message == expected => format!("message={expected:?}"),
        _ => format!(
            "message=unexpected message ({} chars)",
            event.message.chars().count()
        ),
    };
    let fields = event
        .fields
        .iter()
        .map(|(name, value)| format!("{name}={} chars", value.chars().count()))
        .collect::<Vec<_>>()
        .join(", ");
    format!("level={:?} {message} fields=[{fields}]", event.level)
}
