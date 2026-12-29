//! Platform-independent clipboard owner policy.
//!
//! The owner chooses work strictly in order: stop, pending change, oldest
//! queued write, then a due read retry. It owns echo judgement and the
//! read/write ports, so Win32 wiring stays a thin edge around this loop.

use std::panic::{self, AssertUnwindSafe};
use std::time::{Duration, Instant};

use rappel_core::{CapturedContent, RestoreOutcome};

use super::budget::SharedSizeBudget;
use super::capture_policy::{ClipboardSource, TextDecoder, capture_from};
use super::clock::Clock;
use super::echo::{EchoGuard, Probe, Sequence, Verdict};
use super::mailbox::{Mailbox, Work};
use super::restore::{ClipboardWrite, RestoreFailure, execute};
use super::timings::Timings;

/// Opens one read observation of the clipboard.
pub(crate) trait ClipboardObserver {
    type Source: ClipboardSource;

    fn open(&mut self) -> Option<Self::Source>;
}

/// Where the owner reports captures, logs, outcomes and UI wake-ups.
pub(crate) trait OwnerOutputs {
    fn log_restore_failure(&mut self, failure: RestoreFailure);
    /// Logs that a clipboard copy could not be read, without its content.
    fn log_unreadable_copy(&mut self);
    fn queue_capture(&mut self, content: CapturedContent) -> bool;
    fn queue_outcome(&mut self, outcome: RestoreOutcome) -> bool;
    fn wake(&mut self);
}

/// What one synchronous owner step did.
#[cfg(test)]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Step {
    Idle,
    Handled,
    Stopped,
}

/// A pending retry after a read could not open the clipboard.
#[derive(Clone, Copy, Debug)]
struct ReadRetry {
    delay_index: usize,
    due: Instant,
}

/// Startup values the owner needs before it processes any work.
pub(crate) struct OwnerStartup<C> {
    pub(crate) initial_sequence: Sequence,
    pub(crate) timings: Timings,
    pub(crate) clock: C,
}

/// The clipboard owner's decision loop and echo state.
pub(crate) struct Owner<O, D, W, Out, C> {
    mailbox: Mailbox,
    budget: SharedSizeBudget,
    guard: EchoGuard,
    observer: O,
    decoder: D,
    writer: W,
    outputs: Out,
    read_retry_delays: [Duration; 3],
    retry: Option<ReadRetry>,
    clock: C,
}

impl<O, D, W, Out, C> Owner<O, D, W, Out, C>
where
    O: ClipboardObserver,
    D: TextDecoder,
    W: ClipboardWrite,
    Out: OwnerOutputs,
    C: Clock,
{
    pub(crate) fn new(
        mailbox: Mailbox,
        budget: SharedSizeBudget,
        observer: O,
        decoder: D,
        writer: W,
        outputs: Out,
        startup: OwnerStartup<C>,
    ) -> Self {
        let mut guard = EchoGuard::new();
        guard.record_handled(startup.initial_sequence);
        Self {
            mailbox,
            budget,
            guard,
            observer,
            decoder,
            writer,
            outputs,
            read_retry_delays: startup.timings.read_retry_delays,
            retry: None,
            clock: startup.clock,
        }
    }

    #[cfg(any(target_os = "windows", test))]
    pub(crate) fn run(mut self) {
        loop {
            let work = match self.retry {
                Some(retry) => match self.mailbox.next_until(retry.due, &self.clock) {
                    Some(work) => work,
                    None => {
                        self.retry_observe();
                        continue;
                    }
                },
                None => self.mailbox.next(),
            };
            if !self.handle(work) {
                break;
            }
        }
    }

    /// Drives one available work item without blocking.
    #[cfg(test)]
    pub(crate) fn step(&mut self) -> Step {
        if let Some(work) = self.mailbox.try_next() {
            return if self.handle(work) {
                Step::Handled
            } else {
                Step::Stopped
            };
        }
        if self.retry_due() {
            self.retry_observe();
            return Step::Handled;
        }
        Step::Idle
    }

    #[cfg(test)]
    fn retry_due(&self) -> bool {
        self.retry
            .is_some_and(|retry| self.clock.now() >= retry.due)
    }

    /// Handles one work item, returning whether the owner should keep going.
    fn handle(&mut self, work: Work) -> bool {
        match work {
            Work::Stop => return false,
            Work::Change => self.observe_change(),
            Work::Write(content) => self.handle_write(content),
        }
        true
    }

    /// Tries one last read before a Restore that waits behind a read retry.
    fn handle_write(&mut self, content: CapturedContent) {
        let pre_read_failed = self.retry.is_some() && !self.attempt_observe();
        let outcome = self.restore(content);
        if pre_read_failed && outcome == RestoreOutcome::Accepted {
            self.retry = None;
            self.outputs.log_unreadable_copy();
        }
    }

    fn observe_change(&mut self) {
        if !self.attempt_observe() {
            self.schedule_retry(0);
        }
    }

    fn schedule_retry(&mut self, delay_index: usize) {
        self.retry = Some(ReadRetry {
            delay_index,
            due: self.clock.now() + self.read_retry_delays[delay_index],
        });
    }

    fn retry_observe(&mut self) {
        let Some(retry) = self.retry else {
            return;
        };
        if self.attempt_observe() {
            return;
        }
        let next_index = retry.delay_index + 1;
        if next_index < self.read_retry_delays.len() {
            self.schedule_retry(next_index);
        } else {
            self.retry = None;
            self.outputs.log_unreadable_copy();
        }
    }

    /// Attempts one observation and queues an accepted capture.
    ///
    /// The sequence is sampled before anything else so an echo or an already
    /// handled state can close the clipboard without reading descriptors or
    /// blocks. Returns whether the clipboard opened.
    fn attempt_observe(&mut self) -> bool {
        let Some(mut source) = catch_panic(|| self.observer.open()).flatten() else {
            return false;
        };
        self.retry = None;
        let sequence = match catch_panic(|| source.sequence()) {
            Some(sequence) => sequence,
            None => {
                self.guard.observe(None, None);
                drop(source);
                return true;
            }
        };
        match self.guard.probe(sequence) {
            Probe::Echo => {
                self.guard.record_handled(sequence);
                drop(source);
                return true;
            }
            Probe::Handled => {
                drop(source);
                return true;
            }
            Probe::Read => {}
        }
        // A panicking read yields no capture.
        let captured = catch_panic(|| capture_from(&mut source, &self.decoder, self.budget.load()))
            .unwrap_or_default();
        drop(source);

        let verdict = self.guard.observe(sequence, captured.as_ref());
        if let Some(content) = captured
            && matches!(verdict, Verdict::Accept)
            && self.outputs.queue_capture(content)
        {
            self.outputs.wake();
        }
        true
    }

    /// Replaces the clipboard with one capture and reports its outcome.
    fn restore(&mut self, content: CapturedContent) -> RestoreOutcome {
        let outcome = match catch_panic(|| execute(&content, &mut self.guard, &mut self.writer)) {
            Some(report) => {
                for &failure in report.failures() {
                    self.outputs.log_restore_failure(failure);
                }
                report.outcome()
            }
            None => RestoreOutcome::Rejected,
        };
        let queued = self.outputs.queue_outcome(outcome);
        self.mailbox.answer_write();
        if queued {
            self.outputs.wake();
        }
        outcome
    }
}

/// Runs one clipboard call, turning a panic into `None`.
///
/// The process-wide panic hook already logged the panic.
fn catch_panic<T>(call: impl FnOnce() -> T) -> Option<T> {
    panic::catch_unwind(AssertUnwindSafe(call)).ok()
}

#[cfg(test)]
mod tests {
    use std::cell::{Cell, RefCell};
    use std::rc::Rc;
    use std::sync::Arc;

    use rappel_core::{
        Bundle, CapturedContent, ContentFingerprint, FormatRole, Kind, Representation,
        RestoreOutcome, ShellError, SizeBudget,
    };

    use super::super::budget::SharedSizeBudget;
    use super::super::capture_policy::{
        CF_TEXT, CF_UNICODETEXT, CodePage, Descriptor, SizeState, TextDecoder,
    };
    use super::super::clock::Clock;
    use super::super::mailbox::Mailbox;
    use super::super::restore::RestoreFailure;
    use super::*;

    /// One write call the fake clipboard received, in order.
    #[derive(Clone, Debug, Eq, PartialEq)]
    enum WriteCall {
        Open,
        Empty,
        Set { format_id: u32, bytes: Vec<u8> },
        Sequence,
        Close,
    }

    /// Shared in-memory clipboard state seen by both fake ports.
    #[derive(Default)]
    struct FakeState {
        formats: Vec<(u32, Option<Vec<u8>>)>,
        sequence: Sequence,
        read_open_fails: bool,
        write_open_fails: bool,
        empty_fails: bool,
        failing_sets: Vec<u32>,
        panicking_sets: Vec<u32>,
        panic_next_open: bool,
        panic_next_sequence: bool,
        panic_next_read: bool,
        close_fails: bool,
        read_opens: usize,
        descriptor_reads: usize,
        block_reads: usize,
        sequence_reads: usize,
        write_calls: Vec<WriteCall>,
        inject_change: Option<Mailbox>,
    }

    #[derive(Clone)]
    struct FakeClipboard {
        state: Rc<RefCell<FakeState>>,
    }

    impl FakeClipboard {
        fn new() -> Self {
            Self {
                state: Rc::new(RefCell::new(FakeState::default())),
            }
        }

        fn set_text(&self, bytes: &[u8], sequence: Sequence) {
            let mut state = self.state.borrow_mut();
            state.formats = vec![(CF_TEXT, Some(bytes.to_vec()))];
            state.sequence = sequence;
        }

        fn set_formats(&self, formats: &[(u32, Option<&[u8]>)], sequence: Sequence) {
            let mut state = self.state.borrow_mut();
            state.formats = formats
                .iter()
                .map(|(id, bytes)| (*id, bytes.map(|bytes| bytes.to_vec())))
                .collect();
            state.sequence = sequence;
        }

        fn set_empty(&self, sequence: Sequence) {
            let mut state = self.state.borrow_mut();
            state.formats.clear();
            state.sequence = sequence;
        }

        fn read_open_fails(&self) {
            self.state.borrow_mut().read_open_fails = true;
        }

        fn clear_read_open_failure(&self) {
            self.state.borrow_mut().read_open_fails = false;
        }

        fn write_open_fails(&self) {
            self.state.borrow_mut().write_open_fails = true;
        }

        fn empty_fails(&self) {
            self.state.borrow_mut().empty_fails = true;
        }

        fn close_fails(&self) {
            self.state.borrow_mut().close_fails = true;
        }

        fn fail_set(&self, format_id: u32) {
            self.state.borrow_mut().failing_sets.push(format_id);
        }

        fn panic_set(&self, format_id: u32) {
            self.state.borrow_mut().panicking_sets.push(format_id);
        }

        fn panic_next_open(&self) {
            self.state.borrow_mut().panic_next_open = true;
        }

        fn panic_next_sequence(&self) {
            self.state.borrow_mut().panic_next_sequence = true;
        }

        fn panic_next_read(&self) {
            self.state.borrow_mut().panic_next_read = true;
        }

        fn inject_change_during_next_observation(&self, mailbox: Mailbox) {
            self.state.borrow_mut().inject_change = Some(mailbox);
        }

        fn read_opens(&self) -> usize {
            self.state.borrow().read_opens
        }

        fn descriptor_reads(&self) -> usize {
            self.state.borrow().descriptor_reads
        }

        fn block_reads(&self) -> usize {
            self.state.borrow().block_reads
        }

        fn sequence_reads(&self) -> usize {
            self.state.borrow().sequence_reads
        }

        fn write_calls(&self) -> Vec<WriteCall> {
            self.state.borrow().write_calls.clone()
        }
    }

    struct FakeObserver {
        state: Rc<RefCell<FakeState>>,
    }

    struct FakeSource {
        state: Rc<RefCell<FakeState>>,
    }

    impl ClipboardObserver for FakeObserver {
        type Source = FakeSource;

        fn open(&mut self) -> Option<FakeSource> {
            let mut state = self.state.borrow_mut();
            state.read_opens += 1;
            if state.panic_next_open {
                state.panic_next_open = false;
                drop(state);
                panic!("injected clipboard open panic");
            }
            if state.read_open_fails {
                return None;
            }
            drop(state);
            Some(FakeSource {
                state: Rc::clone(&self.state),
            })
        }
    }

    impl ClipboardSource for FakeSource {
        fn descriptors(&mut self) -> Vec<Descriptor> {
            let inject = {
                let mut state = self.state.borrow_mut();
                state.descriptor_reads += 1;
                state.inject_change.take()
            };
            if let Some(mailbox) = inject {
                mailbox.request_change();
            }
            let state = self.state.borrow();
            state
                .formats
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
            let mut state = self.state.borrow_mut();
            state.block_reads += 1;
            if state.panic_next_read {
                state.panic_next_read = false;
                panic!("injected clipboard read panic");
            }
            state
                .formats
                .iter()
                .find(|(format_id, _)| *format_id == descriptor.id)
                .and_then(|(_, bytes)| bytes.as_ref())
                .map(|bytes| Arc::from(bytes.as_slice()))
        }

        fn sequence(&mut self) -> Option<u32> {
            let mut state = self.state.borrow_mut();
            state.sequence_reads += 1;
            if state.panic_next_sequence {
                state.panic_next_sequence = false;
                drop(state);
                panic!("injected clipboard sequence panic");
            }
            state.sequence
        }
    }

    /// Deterministic test decoder that preserves ASCII and Latin-1 bytes.
    #[derive(Clone, Copy)]
    struct FakeDecoder;

    impl TextDecoder for FakeDecoder {
        fn decode(&self, bytes: &[u8], _code_page: CodePage) -> String {
            bytes.iter().map(|&byte| char::from(byte)).collect()
        }

        fn decoded_len(&self, bytes: &[u8], _code_page: CodePage) -> usize {
            bytes.iter().map(|&byte| char::from(byte).len_utf8()).sum()
        }
    }

    struct FakeWriter {
        state: Rc<RefCell<FakeState>>,
    }

    impl super::super::restore::ClipboardWrite for FakeWriter {
        fn open(&mut self) -> bool {
            let mut state = self.state.borrow_mut();
            state.write_calls.push(WriteCall::Open);
            !state.write_open_fails
        }

        fn empty(&mut self) -> bool {
            let mut state = self.state.borrow_mut();
            state.write_calls.push(WriteCall::Empty);
            if state.empty_fails {
                return false;
            }
            state.formats.clear();
            true
        }

        fn set(&mut self, format_id: u32, bytes: &[u8]) -> bool {
            let mut state = self.state.borrow_mut();
            state.write_calls.push(WriteCall::Set {
                format_id,
                bytes: bytes.to_vec(),
            });
            if let Some(index) = state.panicking_sets.iter().position(|id| *id == format_id) {
                state.panicking_sets.remove(index);
                panic!("injected restore write panic");
            }
            if state.failing_sets.contains(&format_id) {
                return false;
            }
            match state.formats.iter_mut().find(|(id, _)| *id == format_id) {
                Some((_, existing)) => *existing = Some(bytes.to_vec()),
                None => state.formats.push((format_id, Some(bytes.to_vec()))),
            }
            if let Some(sequence) = state.sequence {
                state.sequence = Some(sequence + 1);
            }
            true
        }

        fn sequence(&mut self) -> Option<u32> {
            let mut state = self.state.borrow_mut();
            state.write_calls.push(WriteCall::Sequence);
            state.sequence
        }

        fn close(&mut self) -> bool {
            let mut state = self.state.borrow_mut();
            state.write_calls.push(WriteCall::Close);
            !state.close_fails
        }
    }

    /// One output or log event the owner produced, in order.
    #[derive(Clone, Debug, Eq, PartialEq)]
    enum Event {
        Log(RestoreFailure),
        UnreadableCopy,
        QueueCapture(String),
        QueueOutcome(RestoreOutcome),
        Wake,
    }

    #[derive(Clone)]
    struct FakeOutputs {
        events: Rc<RefCell<Vec<Event>>>,
        captures: Rc<RefCell<Vec<CapturedContent>>>,
        queue_capture_ok: Rc<Cell<bool>>,
        queue_outcome_ok: Rc<Cell<bool>>,
    }

    impl FakeOutputs {
        fn new() -> Self {
            Self {
                events: Rc::new(RefCell::new(Vec::new())),
                captures: Rc::new(RefCell::new(Vec::new())),
                queue_capture_ok: Rc::new(Cell::new(true)),
                queue_outcome_ok: Rc::new(Cell::new(true)),
            }
        }

        fn events(&self) -> Vec<Event> {
            self.events.borrow().clone()
        }

        fn captures(&self) -> Vec<CapturedContent> {
            self.captures.borrow().clone()
        }

        fn fail_capture_queue(&self) {
            self.queue_capture_ok.set(false);
        }

        fn fail_outcome_queue(&self) {
            self.queue_outcome_ok.set(false);
        }
    }

    impl OwnerOutputs for FakeOutputs {
        fn log_restore_failure(&mut self, failure: RestoreFailure) {
            self.events.borrow_mut().push(Event::Log(failure));
        }

        fn log_unreadable_copy(&mut self) {
            self.events.borrow_mut().push(Event::UnreadableCopy);
        }

        fn queue_capture(&mut self, content: CapturedContent) -> bool {
            let display = content.display_text().to_owned();
            self.events.borrow_mut().push(Event::QueueCapture(display));
            if !self.queue_capture_ok.get() {
                return false;
            }
            self.captures.borrow_mut().push(content);
            true
        }

        fn queue_outcome(&mut self, outcome: RestoreOutcome) -> bool {
            self.events.borrow_mut().push(Event::QueueOutcome(outcome));
            self.queue_outcome_ok.get()
        }

        fn wake(&mut self) {
            self.events.borrow_mut().push(Event::Wake);
        }
    }

    #[derive(Clone)]
    struct TestClock {
        now: Rc<Cell<Instant>>,
    }

    impl TestClock {
        fn new() -> Self {
            Self {
                now: Rc::new(Cell::new(Instant::now())),
            }
        }

        fn advance(&self, duration: Duration) {
            self.now.set(self.now.get() + duration);
        }
    }

    impl Clock for TestClock {
        fn now(&self) -> Instant {
            self.now.get()
        }
    }

    struct Harness {
        mailbox: Mailbox,
        _lease: super::super::mailbox::OwnerLease,
        clipboard: FakeClipboard,
        budget: SharedSizeBudget,
        outputs: FakeOutputs,
        owner: Owner<FakeObserver, FakeDecoder, FakeWriter, FakeOutputs, TestClock>,
        clock: TestClock,
    }

    impl Harness {
        fn new() -> Self {
            Self::with_timings(Timings::default())
        }

        fn with_initial_sequence(initial_sequence: Sequence) -> Self {
            Self::with_timings_and_sequence(Timings::default(), initial_sequence)
        }

        fn with_timings(timings: Timings) -> Self {
            Self::with_timings_and_sequence(timings, None)
        }

        fn with_timings_and_sequence(timings: Timings, initial_sequence: Sequence) -> Self {
            let mailbox = Mailbox::new();
            let lease = mailbox.acquire_owner();
            let clipboard = FakeClipboard::new();
            let budget = SharedSizeBudget::new(SizeBudget::new(1024));
            let outputs = FakeOutputs::new();
            let observer = FakeObserver {
                state: Rc::clone(&clipboard.state),
            };
            let writer = FakeWriter {
                state: Rc::clone(&clipboard.state),
            };
            let clock = TestClock::new();
            let owner = Owner::new(
                mailbox.clone(),
                budget.clone(),
                observer,
                FakeDecoder,
                writer,
                outputs.clone(),
                OwnerStartup {
                    initial_sequence,
                    timings,
                    clock: clock.clone(),
                },
            );
            Self {
                mailbox,
                _lease: lease,
                clipboard,
                budget,
                outputs,
                owner,
                clock,
            }
        }

        fn advance(&mut self, duration: Duration) {
            self.clock.advance(duration);
        }

        fn step(&mut self) -> Step {
            self.owner.step()
        }
    }

    fn start_with_pending_retry() -> Harness {
        let mut harness = Harness::new();
        harness.clipboard.set_text(b"external", Some(1));
        harness.clipboard.read_open_fails();
        harness.mailbox.request_change();
        assert_eq!(harness.step(), Step::Handled);
        assert_eq!(harness.clipboard.read_opens(), 1);
        assert_eq!(harness.step(), Step::Idle);
        harness
    }

    #[test]
    fn an_observation_decodes_legacy_text_through_the_decoder() {
        let mut harness = Harness::new();
        harness.clipboard.set_text(b"caf\xE9", Some(1));
        harness.mailbox.request_change();

        assert_eq!(harness.step(), Step::Handled);

        let captures = harness.outputs.captures();
        assert_eq!(captures.len(), 1);
        assert_eq!(captures[0].display_text(), "café");
    }

    #[test]
    fn a_burst_of_changes_coalesces_into_one_capture() {
        let mut harness = Harness::new();
        harness.clipboard.set_text(b"burst", Some(1));
        for _ in 0..4 {
            harness.mailbox.request_change();
        }

        assert_eq!(harness.step(), Step::Handled);
        assert_eq!(harness.step(), Step::Idle);

        assert_eq!(harness.clipboard.read_opens(), 1);
        assert_eq!(harness.clipboard.descriptor_reads(), 1);
        let captures = harness.outputs.captures();
        assert_eq!(captures.len(), 1);
        assert_eq!(captures[0].display_text(), "burst");
        assert_eq!(
            harness.outputs.events(),
            vec![Event::QueueCapture("burst".to_owned()), Event::Wake,]
        );
    }

    #[test]
    fn a_pending_change_is_observed_before_a_queued_restore_overwrites_it() {
        let mut harness = Harness::new();
        harness.clipboard.set_text(b"external", Some(1));
        harness
            .mailbox
            .write(CapturedContent::text("restore"))
            .expect("the owner is alive");
        harness.mailbox.request_change();

        assert_eq!(harness.step(), Step::Handled);

        assert_eq!(harness.outputs.captures().len(), 1);
        assert_eq!(harness.outputs.captures()[0].display_text(), "external");
        assert!(harness.clipboard.write_calls().is_empty());

        assert_eq!(harness.step(), Step::Handled);

        assert_eq!(
            harness.outputs.events(),
            vec![
                Event::QueueCapture("external".to_owned()),
                Event::Wake,
                Event::QueueOutcome(RestoreOutcome::Accepted),
                Event::Wake,
            ]
        );
        assert!(!harness.clipboard.write_calls().is_empty());
        assert_eq!(harness.step(), Step::Idle);
    }

    fn utf16_nul(text: &str) -> Vec<u8> {
        text.encode_utf16()
            .chain(std::iter::once(0))
            .flat_map(u16::to_le_bytes)
            .collect()
    }

    fn two_format_capture() -> CapturedContent {
        let first: Arc<[u8]> = Arc::from(&b"first"[..]);
        let second: Arc<[u8]> = Arc::from(utf16_nul("second"));
        let representations = vec![
            Representation::with_role(
                CF_TEXT,
                "CF_TEXT",
                Some(first.len() as u64),
                Some(first),
                FormatRole::Content,
            ),
            Representation::with_role(
                CF_UNICODETEXT,
                "CF_UNICODETEXT",
                Some(second.len() as u64),
                Some(second),
                FormatRole::Content,
            ),
        ];
        CapturedContent::new(
            "first",
            Kind::Other,
            Bundle::new(representations),
            None,
            ContentFingerprint::of_display_text("first"),
        )
    }

    fn retained_text(capture: &CapturedContent) -> Option<Vec<u8>> {
        capture
            .bundle()
            .iter()
            .find(|representation| representation.format_id() == CF_TEXT)
            .and_then(|representation| representation.bytes())
            .map(|bytes| bytes.to_vec())
    }

    #[test]
    fn queued_writes_execute_in_fifo_order() {
        let mut harness = Harness::new();
        harness
            .mailbox
            .write(CapturedContent::text("first"))
            .expect("the owner is alive");
        harness
            .mailbox
            .write(CapturedContent::text("second"))
            .expect("the owner is alive");

        assert_eq!(harness.step(), Step::Handled);
        assert_eq!(harness.step(), Step::Handled);
        assert_eq!(harness.step(), Step::Idle);

        assert_eq!(
            harness.clipboard.write_calls(),
            vec![
                WriteCall::Open,
                WriteCall::Empty,
                WriteCall::Set {
                    format_id: CF_UNICODETEXT,
                    bytes: utf16_nul("first"),
                },
                WriteCall::Sequence,
                WriteCall::Close,
                WriteCall::Open,
                WriteCall::Empty,
                WriteCall::Set {
                    format_id: CF_UNICODETEXT,
                    bytes: utf16_nul("second"),
                },
                WriteCall::Sequence,
                WriteCall::Close,
            ]
        );
        assert_eq!(
            harness.outputs.events(),
            vec![
                Event::QueueOutcome(RestoreOutcome::Accepted),
                Event::Wake,
                Event::QueueOutcome(RestoreOutcome::Accepted),
                Event::Wake,
            ]
        );
    }

    #[test]
    fn stop_is_prioritized_over_changes_and_writes() {
        let mut harness = Harness::new();
        harness.clipboard.set_text(b"external", Some(1));
        harness
            .mailbox
            .write(CapturedContent::text("queued"))
            .expect("the owner is alive");
        harness.mailbox.request_change();
        harness.mailbox.stop();

        assert_eq!(harness.step(), Step::Stopped);

        assert_eq!(harness.clipboard.read_opens(), 0);
        assert!(harness.clipboard.write_calls().is_empty());
        assert!(harness.outputs.captures().is_empty());
        assert!(harness.outputs.events().is_empty());
    }

    #[test]
    fn a_write_after_stop_reports_stopped() {
        let mailbox = Mailbox::new();
        let _lease = mailbox.acquire_owner();
        mailbox.stop();

        assert_eq!(
            mailbox.write(CapturedContent::text("late")),
            Err(ShellError::Stopped)
        );
    }

    #[test]
    fn writes_are_stopped_without_an_owner_or_after_the_lease_drops() {
        let mailbox = Mailbox::new();
        assert_eq!(
            mailbox.write(CapturedContent::text("before owner")),
            Err(ShellError::Stopped)
        );

        let lease = mailbox.acquire_owner();
        assert!(mailbox.write(CapturedContent::text("while alive")).is_ok());
        drop(lease);

        assert_eq!(
            mailbox.write(CapturedContent::text("after exit")),
            Err(ShellError::Stopped)
        );
    }

    #[test]
    fn a_change_during_an_observation_is_handled_next() {
        let mut harness = Harness::new();
        harness.clipboard.set_text(b"one", Some(1));
        harness
            .clipboard
            .inject_change_during_next_observation(harness.mailbox.clone());
        harness.mailbox.request_change();

        assert_eq!(harness.step(), Step::Handled);
        harness.clipboard.set_text(b"two", Some(2));
        assert_eq!(harness.step(), Step::Handled);
        assert_eq!(harness.step(), Step::Idle);

        assert_eq!(harness.clipboard.read_opens(), 2);
        assert_eq!(harness.clipboard.descriptor_reads(), 2);
        let displays: Vec<String> = harness
            .outputs
            .captures()
            .into_iter()
            .map(|capture| capture.display_text().to_owned())
            .collect();
        assert_eq!(displays, vec!["one".to_owned(), "two".to_owned()]);
        assert_eq!(
            harness.outputs.events(),
            vec![
                Event::QueueCapture("one".to_owned()),
                Event::Wake,
                Event::QueueCapture("two".to_owned()),
                Event::Wake,
            ]
        );
    }

    #[test]
    fn each_capture_reads_the_current_size_budget() {
        let mut harness = Harness::new();
        harness.clipboard.set_text(b"hello", Some(1));

        harness.budget.set(SizeBudget::new(3));
        harness.mailbox.request_change();
        assert_eq!(harness.step(), Step::Handled);

        harness.clipboard.set_text(b"hello", Some(2));
        harness.budget.set(SizeBudget::new(8));
        harness.mailbox.request_change();
        assert_eq!(harness.step(), Step::Handled);
        assert_eq!(harness.step(), Step::Idle);

        let captures = harness.outputs.captures();
        assert_eq!(captures.len(), 2);
        assert_eq!(retained_text(&captures[0]), None);
        assert_eq!(retained_text(&captures[1]), Some(b"hello".to_vec()));
    }

    #[test]
    fn restore_failures_are_logged_in_order_before_the_outcome_and_wake() {
        let mut harness = Harness::new();
        harness.clipboard.empty_fails();
        harness.clipboard.close_fails();
        harness
            .mailbox
            .write(CapturedContent::text("secret"))
            .expect("the owner is alive");

        assert_eq!(harness.step(), Step::Handled);

        assert_eq!(
            harness.outputs.events(),
            vec![
                Event::Log(RestoreFailure::Empty),
                Event::Log(RestoreFailure::Close),
                Event::QueueOutcome(RestoreOutcome::Rejected),
                Event::Wake,
            ]
        );
        assert_eq!(
            harness.clipboard.write_calls(),
            vec![WriteCall::Open, WriteCall::Empty, WriteCall::Close,]
        );
    }

    #[test]
    fn a_failed_format_is_logged_by_id_without_its_content() {
        let mut harness = Harness::new();
        harness.clipboard.fail_set(CF_UNICODETEXT);
        harness
            .mailbox
            .write(CapturedContent::text("secret"))
            .expect("the owner is alive");

        assert_eq!(harness.step(), Step::Handled);

        assert_eq!(
            harness.outputs.events(),
            vec![
                Event::Log(RestoreFailure::Set(CF_UNICODETEXT)),
                Event::QueueOutcome(RestoreOutcome::Rejected),
                Event::Wake,
            ]
        );
    }

    #[test]
    fn a_failed_capture_queue_does_not_wake_the_ui() {
        let mut harness = Harness::new();
        harness.clipboard.set_text(b"hello", Some(1));
        harness.outputs.fail_capture_queue();
        harness.mailbox.request_change();

        assert_eq!(harness.step(), Step::Handled);

        assert_eq!(
            harness.outputs.events(),
            vec![Event::QueueCapture("hello".to_owned())]
        );
        assert!(harness.outputs.captures().is_empty());
    }

    #[test]
    fn a_failed_outcome_queue_does_not_wake_the_ui() {
        let mut harness = Harness::new();
        harness.outputs.fail_outcome_queue();
        harness
            .mailbox
            .write(CapturedContent::text("secret"))
            .expect("the owner is alive");

        assert_eq!(harness.step(), Step::Handled);

        assert_eq!(
            harness.outputs.events(),
            vec![Event::QueueOutcome(RestoreOutcome::Accepted)]
        );
    }

    #[test]
    fn an_empty_observation_produces_no_capture_or_wake() {
        let mut harness = Harness::new();
        harness.clipboard.set_empty(Some(1));
        harness.mailbox.request_change();

        assert_eq!(harness.step(), Step::Handled);

        assert_eq!(harness.clipboard.read_opens(), 1);
        assert!(harness.outputs.captures().is_empty());
        assert!(harness.outputs.events().is_empty());
    }

    #[test]
    fn an_observation_open_failure_produces_no_capture_or_wake() {
        let mut harness = Harness::new();
        harness.clipboard.read_open_fails();
        harness.mailbox.request_change();

        assert_eq!(harness.step(), Step::Handled);

        assert_eq!(harness.clipboard.read_opens(), 1);
        assert!(harness.outputs.captures().is_empty());
        assert!(harness.outputs.events().is_empty());
    }

    #[test]
    fn a_restore_open_failure_is_logged_before_the_outcome_and_wake() {
        let mut harness = Harness::new();
        harness.clipboard.write_open_fails();
        harness
            .mailbox
            .write(CapturedContent::text("secret"))
            .expect("the owner is alive");

        assert_eq!(harness.step(), Step::Handled);

        assert_eq!(
            harness.outputs.events(),
            vec![
                Event::Log(RestoreFailure::Open),
                Event::QueueOutcome(RestoreOutcome::Rejected),
                Event::Wake,
            ]
        );
    }

    #[test]
    fn repeated_notifications_after_a_restore_echo_stay_suppressed() {
        let mut harness = Harness::new();
        harness.clipboard.set_text(b"initial", Some(1));
        harness
            .mailbox
            .write(CapturedContent::text("restored"))
            .expect("the owner is alive");
        assert_eq!(harness.step(), Step::Handled);
        assert_eq!(
            harness.outputs.events(),
            vec![Event::QueueOutcome(RestoreOutcome::Accepted), Event::Wake,]
        );

        for _ in 0..3 {
            harness.mailbox.request_change();
            assert_eq!(harness.step(), Step::Handled);
        }

        assert_eq!(harness.clipboard.read_opens(), 3);
        assert_eq!(harness.clipboard.descriptor_reads(), 0);
        assert_eq!(harness.clipboard.block_reads(), 0);
        assert!(harness.outputs.captures().is_empty());
        assert_eq!(
            harness.outputs.events(),
            vec![Event::QueueOutcome(RestoreOutcome::Accepted), Event::Wake,]
        );
    }

    #[test]
    fn an_untouched_restore_failure_preserves_an_armed_echo_expectation() {
        let mut harness = Harness::new();
        harness.clipboard.set_text(b"initial", Some(1));
        harness
            .mailbox
            .write(CapturedContent::text("restored"))
            .expect("the owner is alive");
        assert_eq!(harness.step(), Step::Handled);

        harness.clipboard.write_open_fails();
        harness
            .mailbox
            .write(CapturedContent::text("blocked"))
            .expect("the owner is alive");
        assert_eq!(harness.step(), Step::Handled);

        harness.mailbox.request_change();
        assert_eq!(harness.step(), Step::Handled);

        assert_eq!(harness.clipboard.descriptor_reads(), 0);
        assert!(harness.outputs.captures().is_empty());
    }

    #[test]
    fn an_emptied_restore_with_no_written_format_clears_an_armed_echo_expectation() {
        let mut harness = Harness::new();
        harness.clipboard.set_text(b"initial", Some(1));
        harness
            .mailbox
            .write(CapturedContent::text("restored"))
            .expect("the owner is alive");
        assert_eq!(harness.step(), Step::Handled);

        harness.clipboard.fail_set(CF_UNICODETEXT);
        harness
            .mailbox
            .write(CapturedContent::text("failed"))
            .expect("the owner is alive");
        assert_eq!(harness.step(), Step::Handled);

        harness.clipboard.set_text(b"external", Some(2));
        harness.mailbox.request_change();
        assert_eq!(harness.step(), Step::Handled);

        let captures = harness.outputs.captures();
        assert_eq!(captures.len(), 1);
        assert_eq!(captures[0].display_text(), "external");
    }

    #[test]
    fn a_duplicate_notification_for_a_handled_sequence_skips_without_reading_content() {
        let mut harness = Harness::new();
        harness.clipboard.set_text(b"external", Some(5));
        harness.mailbox.request_change();
        assert_eq!(harness.step(), Step::Handled);
        assert_eq!(harness.outputs.captures().len(), 1);
        let descriptor_reads = harness.clipboard.descriptor_reads();
        let block_reads = harness.clipboard.block_reads();
        let events = harness.outputs.events();
        assert!(descriptor_reads > 0);
        assert!(block_reads > 0);
        let read_opens = harness.clipboard.read_opens();

        harness.mailbox.request_change();
        assert_eq!(harness.step(), Step::Handled);

        assert_eq!(harness.clipboard.read_opens(), read_opens + 1);
        assert_eq!(harness.clipboard.descriptor_reads(), descriptor_reads);
        assert_eq!(harness.clipboard.block_reads(), block_reads);
        assert_eq!(harness.outputs.captures().len(), 1);
        assert_eq!(harness.outputs.events(), events);
    }

    #[test]
    fn an_empty_observation_records_its_sequence_as_handled() {
        let mut harness = Harness::new();
        harness.clipboard.set_empty(Some(9));
        harness.mailbox.request_change();
        assert_eq!(harness.step(), Step::Handled);

        assert_eq!(harness.clipboard.read_opens(), 1);
        assert_eq!(harness.clipboard.descriptor_reads(), 1);
        assert!(harness.outputs.captures().is_empty());
        assert!(harness.outputs.events().is_empty());

        harness.mailbox.request_change();
        assert_eq!(harness.step(), Step::Handled);

        assert_eq!(harness.clipboard.read_opens(), 2);
        assert_eq!(harness.clipboard.descriptor_reads(), 1);
        assert!(harness.outputs.captures().is_empty());
        assert!(harness.outputs.events().is_empty());
    }

    #[test]
    fn an_observation_open_failure_records_nothing_and_later_observations_work() {
        let mut harness = Harness::new();
        harness.clipboard.read_open_fails();
        harness.mailbox.request_change();
        assert_eq!(harness.step(), Step::Handled);

        assert_eq!(harness.clipboard.read_opens(), 1);
        assert_eq!(harness.clipboard.sequence_reads(), 0);
        assert_eq!(harness.clipboard.descriptor_reads(), 0);
        assert!(harness.outputs.events().is_empty());

        harness.clipboard.clear_read_open_failure();
        harness.clipboard.set_text(b"later", Some(3));
        harness.mailbox.request_change();
        assert_eq!(harness.step(), Step::Handled);

        let captures = harness.outputs.captures();
        assert_eq!(captures.len(), 1);
        assert_eq!(captures[0].display_text(), "later");
        assert_eq!(
            harness.outputs.events(),
            vec![Event::QueueCapture("later".to_owned()), Event::Wake,]
        );
    }

    #[test]
    fn an_observation_open_failure_preserves_an_armed_expectation() {
        let mut harness = Harness::new();
        harness.clipboard.set_text(b"initial", Some(1));
        harness
            .mailbox
            .write(CapturedContent::text("restored"))
            .expect("the owner is alive");
        assert_eq!(harness.step(), Step::Handled);
        let events = harness.outputs.events();

        harness.clipboard.read_open_fails();
        harness.mailbox.request_change();
        assert_eq!(harness.step(), Step::Handled);
        assert!(harness.outputs.captures().is_empty());

        harness.clipboard.clear_read_open_failure();
        harness.mailbox.request_change();
        assert_eq!(harness.step(), Step::Handled);

        assert_eq!(harness.clipboard.descriptor_reads(), 0);
        assert_eq!(harness.clipboard.block_reads(), 0);
        assert_eq!(harness.outputs.events(), events);
    }

    #[test]
    fn a_busy_read_is_retried_at_the_production_delays_until_it_succeeds() {
        let mut harness = Harness::new();
        harness.clipboard.set_text(b"arrived", Some(1));
        harness.clipboard.read_open_fails();
        harness.mailbox.request_change();

        assert_eq!(harness.step(), Step::Handled);
        assert_eq!(harness.clipboard.read_opens(), 1);
        assert!(harness.outputs.events().is_empty());

        harness.advance(Duration::from_millis(250) - Duration::from_nanos(1));
        assert_eq!(harness.step(), Step::Idle);
        assert_eq!(harness.clipboard.read_opens(), 1);

        harness.advance(Duration::from_nanos(1));
        assert_eq!(harness.step(), Step::Handled);
        assert_eq!(harness.clipboard.read_opens(), 2);
        assert!(harness.outputs.events().is_empty());

        harness.advance(Duration::from_millis(500) - Duration::from_nanos(1));
        assert_eq!(harness.step(), Step::Idle);
        assert_eq!(harness.clipboard.read_opens(), 2);

        harness.advance(Duration::from_nanos(1));
        assert_eq!(harness.step(), Step::Handled);
        assert_eq!(harness.clipboard.read_opens(), 3);
        assert!(harness.outputs.events().is_empty());

        harness.advance(Duration::from_secs(1) - Duration::from_nanos(1));
        assert_eq!(harness.step(), Step::Idle);
        assert_eq!(harness.clipboard.read_opens(), 3);

        harness.clipboard.clear_read_open_failure();
        harness.advance(Duration::from_nanos(1));
        assert_eq!(harness.step(), Step::Handled);
        assert_eq!(harness.clipboard.read_opens(), 4);

        let captures = harness.outputs.captures();
        assert_eq!(captures.len(), 1);
        assert_eq!(captures[0].display_text(), "arrived");
        assert_eq!(
            harness.outputs.events(),
            vec![Event::QueueCapture("arrived".to_owned()), Event::Wake]
        );

        harness.advance(Duration::from_secs(10));
        assert_eq!(harness.step(), Step::Idle);
        assert_eq!(harness.clipboard.read_opens(), 4);
        assert_eq!(harness.outputs.captures().len(), 1);
        assert_eq!(
            harness.outputs.events(),
            vec![Event::QueueCapture("arrived".to_owned()), Event::Wake]
        );
    }

    #[test]
    fn a_read_that_stays_busy_through_the_last_retry_logs_once_and_gives_up() {
        let mut harness = Harness::new();
        harness.clipboard.set_text(b"secret", Some(1));
        harness.clipboard.read_open_fails();
        harness.mailbox.request_change();

        assert_eq!(harness.step(), Step::Handled);
        assert_eq!(harness.clipboard.read_opens(), 1);
        assert!(harness.outputs.events().is_empty());

        harness.advance(Duration::from_millis(250));
        assert_eq!(harness.step(), Step::Handled);
        assert_eq!(harness.clipboard.read_opens(), 2);
        assert!(harness.outputs.events().is_empty());

        harness.advance(Duration::from_millis(500));
        assert_eq!(harness.step(), Step::Handled);
        assert_eq!(harness.clipboard.read_opens(), 3);
        assert!(harness.outputs.events().is_empty());

        harness.advance(Duration::from_secs(1));
        assert_eq!(harness.step(), Step::Handled);
        assert_eq!(harness.clipboard.read_opens(), 4);
        assert_eq!(harness.outputs.events(), vec![Event::UnreadableCopy]);

        harness.advance(Duration::from_secs(60));
        assert_eq!(harness.step(), Step::Idle);
        assert_eq!(harness.clipboard.read_opens(), 4);
        assert_eq!(harness.outputs.events(), vec![Event::UnreadableCopy]);
        assert!(harness.outputs.captures().is_empty());
    }

    #[test]
    fn stop_wins_over_a_due_retry() {
        let mut harness = start_with_pending_retry();
        harness.advance(Duration::from_millis(250));
        harness.mailbox.stop();

        assert_eq!(harness.step(), Step::Stopped);
        assert_eq!(harness.clipboard.read_opens(), 1);
        assert!(harness.outputs.events().is_empty());
    }

    #[test]
    fn a_pending_change_wins_over_a_due_retry_and_restarts_the_schedule() {
        let mut harness = start_with_pending_retry();
        harness.advance(Duration::from_millis(300));
        harness.mailbox.request_change();

        assert_eq!(harness.step(), Step::Handled);
        assert_eq!(harness.clipboard.read_opens(), 2);

        harness.advance(Duration::from_millis(250) - Duration::from_nanos(1));
        assert_eq!(harness.step(), Step::Idle);
        assert_eq!(harness.clipboard.read_opens(), 2);

        harness.advance(Duration::from_nanos(1));
        assert_eq!(harness.step(), Step::Handled);
        assert_eq!(harness.clipboard.read_opens(), 3);
    }

    #[test]
    fn a_due_retry_runs_only_when_no_higher_priority_work_is_ready() {
        let mut harness = start_with_pending_retry();
        harness.advance(Duration::from_millis(250));

        assert_eq!(harness.step(), Step::Handled);
        assert_eq!(harness.clipboard.read_opens(), 2);

        harness.advance(Duration::from_millis(500) - Duration::from_nanos(1));
        assert_eq!(harness.step(), Step::Idle);
        assert_eq!(harness.clipboard.read_opens(), 2);
    }

    #[test]
    fn a_new_change_during_a_retry_wait_restarts_the_schedule_from_the_first_delay() {
        let mut harness = start_with_pending_retry();
        harness.advance(Duration::from_millis(100));
        harness.mailbox.request_change();

        assert_eq!(harness.step(), Step::Handled);
        assert_eq!(harness.clipboard.read_opens(), 2);

        harness.advance(Duration::from_millis(150));
        assert_eq!(harness.step(), Step::Idle);
        assert_eq!(harness.clipboard.read_opens(), 2);

        harness.advance(Duration::from_millis(100) - Duration::from_nanos(1));
        assert_eq!(harness.step(), Step::Idle);
        assert_eq!(harness.clipboard.read_opens(), 2);

        harness.advance(Duration::from_nanos(1));
        assert_eq!(harness.step(), Step::Handled);
        assert_eq!(harness.clipboard.read_opens(), 3);
        assert!(harness.outputs.events().is_empty());
    }

    #[test]
    fn a_successful_new_change_during_a_retry_wait_captures_and_clears_the_retry() {
        let mut harness = start_with_pending_retry();
        harness.advance(Duration::from_millis(100));
        harness.clipboard.clear_read_open_failure();
        harness.clipboard.set_text(b"fresh", Some(2));
        harness.mailbox.request_change();

        assert_eq!(harness.step(), Step::Handled);
        assert_eq!(harness.clipboard.read_opens(), 2);
        let captures = harness.outputs.captures();
        assert_eq!(captures.len(), 1);
        assert_eq!(captures[0].display_text(), "fresh");
        assert_eq!(
            harness.outputs.events(),
            vec![Event::QueueCapture("fresh".to_owned()), Event::Wake]
        );

        harness.advance(Duration::from_secs(10));
        assert_eq!(harness.step(), Step::Idle);
        assert_eq!(harness.clipboard.read_opens(), 2);
        assert_eq!(
            harness.outputs.events(),
            vec![Event::QueueCapture("fresh".to_owned()), Event::Wake]
        );
    }

    #[test]
    fn a_queued_write_wins_over_a_due_retry() {
        let mut harness = start_with_pending_retry();
        harness.advance(Duration::from_millis(250));
        harness.clipboard.clear_read_open_failure();
        harness.clipboard.set_text(b"external", Some(1));
        harness
            .mailbox
            .write(CapturedContent::text("restore"))
            .expect("the owner is alive");

        assert_eq!(harness.step(), Step::Handled);
        assert_eq!(harness.clipboard.read_opens(), 2);
        assert_eq!(
            harness.outputs.events(),
            vec![
                Event::QueueCapture("external".to_owned()),
                Event::Wake,
                Event::QueueOutcome(RestoreOutcome::Accepted),
                Event::Wake,
            ]
        );

        harness.advance(Duration::from_secs(10));
        assert_eq!(harness.step(), Step::Idle);
        assert_eq!(harness.clipboard.read_opens(), 2);
    }

    #[test]
    fn a_write_during_a_retry_wait_captures_when_the_pre_read_succeeds() {
        let mut harness = start_with_pending_retry();
        harness.advance(Duration::from_millis(100));
        harness.clipboard.clear_read_open_failure();
        harness.clipboard.set_text(b"external", Some(1));
        harness
            .mailbox
            .write(CapturedContent::text("restore"))
            .expect("the owner is alive");

        assert_eq!(harness.step(), Step::Handled);
        assert_eq!(harness.clipboard.read_opens(), 2);
        assert_eq!(
            harness.outputs.events(),
            vec![
                Event::QueueCapture("external".to_owned()),
                Event::Wake,
                Event::QueueOutcome(RestoreOutcome::Accepted),
                Event::Wake,
            ]
        );
        let captures = harness.outputs.captures();
        assert_eq!(captures.len(), 1);
        assert_eq!(captures[0].display_text(), "external");

        harness.advance(Duration::from_secs(10));
        assert_eq!(harness.step(), Step::Idle);
        assert_eq!(harness.clipboard.read_opens(), 2);
        assert_eq!(harness.outputs.captures().len(), 1);
        assert_eq!(
            harness.outputs.events(),
            vec![
                Event::QueueCapture("external".to_owned()),
                Event::Wake,
                Event::QueueOutcome(RestoreOutcome::Accepted),
                Event::Wake,
            ]
        );
    }

    #[test]
    fn a_write_during_a_retry_wait_that_fails_to_read_and_restores_logs_the_lost_copy_and_cancels_the_retry()
     {
        let mut harness = start_with_pending_retry();
        harness.advance(Duration::from_millis(100));
        harness
            .mailbox
            .write(CapturedContent::text("restore"))
            .expect("the owner is alive");

        assert_eq!(harness.step(), Step::Handled);
        assert_eq!(harness.clipboard.read_opens(), 2);
        assert_eq!(
            harness.outputs.events(),
            vec![
                Event::QueueOutcome(RestoreOutcome::Accepted),
                Event::Wake,
                Event::UnreadableCopy,
            ]
        );
        assert!(harness.outputs.captures().is_empty());

        harness.advance(Duration::from_secs(10));
        assert_eq!(harness.step(), Step::Idle);
        assert_eq!(harness.clipboard.read_opens(), 2);
        assert_eq!(
            harness.outputs.events(),
            vec![
                Event::QueueOutcome(RestoreOutcome::Accepted),
                Event::Wake,
                Event::UnreadableCopy,
            ]
        );
    }

    #[test]
    fn a_write_during_a_retry_wait_that_fails_to_read_and_is_rejected_keeps_the_retry_schedule() {
        let mut harness = start_with_pending_retry();
        harness.advance(Duration::from_millis(100));
        harness.clipboard.write_open_fails();
        harness
            .mailbox
            .write(CapturedContent::text("restore"))
            .expect("the owner is alive");

        assert_eq!(harness.step(), Step::Handled);
        assert_eq!(harness.clipboard.read_opens(), 2);
        assert_eq!(
            harness.outputs.events(),
            vec![
                Event::Log(RestoreFailure::Open),
                Event::QueueOutcome(RestoreOutcome::Rejected),
                Event::Wake,
            ]
        );

        harness.advance(Duration::from_millis(149));
        assert_eq!(harness.step(), Step::Idle);
        assert_eq!(harness.clipboard.read_opens(), 2);

        harness.advance(Duration::from_millis(1));
        assert_eq!(harness.step(), Step::Handled);
        assert_eq!(harness.clipboard.read_opens(), 3);

        harness.advance(Duration::from_millis(500));
        assert_eq!(harness.step(), Step::Handled);
        assert_eq!(harness.clipboard.read_opens(), 4);

        harness.clipboard.clear_read_open_failure();
        harness.clipboard.set_text(b"later", Some(5));
        harness.advance(Duration::from_secs(1));
        assert_eq!(harness.step(), Step::Handled);
        assert_eq!(harness.clipboard.read_opens(), 5);
        let captures = harness.outputs.captures();
        assert_eq!(captures.len(), 1);
        assert_eq!(captures[0].display_text(), "later");

        let events = harness.outputs.events();
        assert_eq!(events.len(), 5);
        assert_eq!(
            &events[..3],
            &[
                Event::Log(RestoreFailure::Open),
                Event::QueueOutcome(RestoreOutcome::Rejected),
                Event::Wake,
            ]
        );
        assert_eq!(
            &events[3..],
            &[Event::QueueCapture("later".to_owned()), Event::Wake]
        );
        assert!(!events.contains(&Event::UnreadableCopy));
    }

    #[test]
    fn a_restore_open_failure_does_not_schedule_a_read_retry() {
        let mut harness = Harness::new();
        harness.clipboard.write_open_fails();
        harness
            .mailbox
            .write(CapturedContent::text("restore"))
            .expect("the owner is alive");

        assert_eq!(harness.step(), Step::Handled);
        assert_eq!(
            harness.outputs.events(),
            vec![
                Event::Log(RestoreFailure::Open),
                Event::QueueOutcome(RestoreOutcome::Rejected),
                Event::Wake,
            ]
        );
        assert_eq!(harness.clipboard.read_opens(), 0);

        harness.advance(Duration::from_secs(60));
        assert_eq!(harness.step(), Step::Idle);
        assert_eq!(harness.clipboard.read_opens(), 0);
        assert_eq!(
            harness.outputs.events(),
            vec![
                Event::Log(RestoreFailure::Open),
                Event::QueueOutcome(RestoreOutcome::Rejected),
                Event::Wake,
            ]
        );
    }

    #[test]
    fn custom_read_retry_delays_are_used() {
        let timings = Timings {
            read_retry_delays: [
                Duration::from_millis(10),
                Duration::from_millis(20),
                Duration::from_millis(30),
            ],
            ..Timings::default()
        };
        let mut harness = Harness::with_timings(timings);
        harness.clipboard.set_text(b"custom", Some(1));
        harness.clipboard.read_open_fails();
        harness.mailbox.request_change();
        assert_eq!(harness.step(), Step::Handled);

        harness.advance(Duration::from_millis(10) - Duration::from_nanos(1));
        assert_eq!(harness.step(), Step::Idle);
        harness.advance(Duration::from_nanos(1));
        assert_eq!(harness.step(), Step::Handled);
        assert_eq!(harness.clipboard.read_opens(), 2);

        harness.advance(Duration::from_millis(20) - Duration::from_nanos(1));
        assert_eq!(harness.step(), Step::Idle);
        harness.advance(Duration::from_nanos(1));
        assert_eq!(harness.step(), Step::Handled);
        assert_eq!(harness.clipboard.read_opens(), 3);

        harness.advance(Duration::from_millis(30) - Duration::from_nanos(1));
        assert_eq!(harness.step(), Step::Idle);
        harness.clipboard.clear_read_open_failure();
        harness.advance(Duration::from_nanos(1));
        assert_eq!(harness.step(), Step::Handled);
        assert_eq!(harness.clipboard.read_opens(), 4);
        assert_eq!(harness.outputs.captures().len(), 1);
        assert_eq!(harness.outputs.captures()[0].display_text(), "custom");
    }

    #[test]
    fn identical_external_content_under_a_new_sequence_is_captured_and_clears_the_echo() {
        let mut harness = Harness::new();
        harness.clipboard.set_text(b"initial", Some(10));
        harness
            .mailbox
            .write(CapturedContent::text("same"))
            .expect("the owner is alive");
        assert_eq!(harness.step(), Step::Handled);

        let restored_bytes = utf16_nul("same");
        harness.clipboard.set_formats(
            &[(CF_UNICODETEXT, Some(restored_bytes.as_slice()))],
            Some(12),
        );
        harness.mailbox.request_change();
        assert_eq!(harness.step(), Step::Handled);

        let captures = harness.outputs.captures();
        assert_eq!(captures.len(), 1);
        assert_eq!(captures[0].display_text(), "same");
        assert_eq!(
            harness.outputs.events(),
            vec![
                Event::QueueOutcome(RestoreOutcome::Accepted),
                Event::Wake,
                Event::QueueCapture("same".to_owned()),
                Event::Wake,
            ]
        );

        harness.clipboard.set_formats(
            &[(CF_UNICODETEXT, Some(restored_bytes.as_slice()))],
            Some(11),
        );
        harness.mailbox.request_change();
        assert_eq!(harness.step(), Step::Handled);

        assert_eq!(harness.outputs.captures().len(), 2);
    }

    #[test]
    fn an_unreadable_observation_at_a_different_sequence_clears_the_expectation() {
        let mut harness = Harness::new();
        harness.clipboard.set_text(b"initial", Some(10));
        harness
            .mailbox
            .write(CapturedContent::text("restored"))
            .expect("the owner is alive");
        assert_eq!(harness.step(), Step::Handled);
        let restored_bytes = utf16_nul("restored");

        harness.clipboard.set_empty(Some(12));
        harness.mailbox.request_change();
        assert_eq!(harness.step(), Step::Handled);
        assert!(harness.outputs.captures().is_empty());

        harness.clipboard.set_formats(
            &[(CF_UNICODETEXT, Some(restored_bytes.as_slice()))],
            Some(11),
        );
        harness.mailbox.request_change();
        assert_eq!(harness.step(), Step::Handled);

        let captures = harness.outputs.captures();
        assert_eq!(captures.len(), 1);
        assert_eq!(captures[0].display_text(), "restored");
        assert_eq!(
            harness.outputs.events(),
            vec![
                Event::QueueOutcome(RestoreOutcome::Accepted),
                Event::Wake,
                Event::QueueCapture("restored".to_owned()),
                Event::Wake,
            ]
        );
    }

    #[test]
    fn without_a_sequence_a_matching_restore_echo_stays_suppressed_until_mismatch() {
        let mut harness = Harness::new();
        harness
            .mailbox
            .write(CapturedContent::text("restored"))
            .expect("the owner is alive");
        assert_eq!(harness.step(), Step::Handled);
        assert_eq!(
            harness.outputs.events(),
            vec![Event::QueueOutcome(RestoreOutcome::Accepted), Event::Wake,]
        );

        let matching = utf16_nul("restored");
        harness
            .clipboard
            .set_formats(&[(CF_UNICODETEXT, Some(matching.as_slice()))], None);
        for _ in 0..2 {
            harness.mailbox.request_change();
            assert_eq!(harness.step(), Step::Handled);
        }
        assert!(harness.outputs.captures().is_empty());
        assert_eq!(
            harness.outputs.events(),
            vec![Event::QueueOutcome(RestoreOutcome::Accepted), Event::Wake,]
        );

        let mismatch = utf16_nul("external");
        harness
            .clipboard
            .set_formats(&[(CF_UNICODETEXT, Some(mismatch.as_slice()))], None);
        harness.mailbox.request_change();
        assert_eq!(harness.step(), Step::Handled);
        let captures = harness.outputs.captures();
        assert_eq!(captures.len(), 1);
        assert_eq!(captures[0].display_text(), "external");

        harness
            .clipboard
            .set_formats(&[(CF_UNICODETEXT, Some(matching.as_slice()))], None);
        harness.mailbox.request_change();
        assert_eq!(harness.step(), Step::Handled);
        let captures = harness.outputs.captures();
        assert_eq!(captures.len(), 2);
        assert_eq!(captures[1].display_text(), "restored");
        assert_eq!(
            harness.outputs.events(),
            vec![
                Event::QueueOutcome(RestoreOutcome::Accepted),
                Event::Wake,
                Event::QueueCapture("external".to_owned()),
                Event::Wake,
                Event::QueueCapture("restored".to_owned()),
                Event::Wake,
            ]
        );
    }

    #[test]
    fn a_panicking_capture_read_yields_no_capture_and_records_its_sequence() {
        let mut harness = Harness::new();
        harness.clipboard.set_text(b"boom", Some(4));
        harness.clipboard.panic_next_read();
        harness.mailbox.request_change();

        assert_eq!(harness.step(), Step::Handled);

        assert_eq!(harness.clipboard.read_opens(), 1);
        assert_eq!(harness.clipboard.sequence_reads(), 1);
        assert_eq!(harness.clipboard.descriptor_reads(), 1);
        assert_eq!(harness.clipboard.block_reads(), 1);
        assert!(harness.outputs.captures().is_empty());
        assert!(harness.outputs.events().is_empty());

        harness.mailbox.request_change();
        assert_eq!(harness.step(), Step::Handled);

        assert_eq!(harness.clipboard.read_opens(), 2);
        assert_eq!(harness.clipboard.sequence_reads(), 2);
        assert_eq!(harness.clipboard.descriptor_reads(), 1);
        assert_eq!(harness.clipboard.block_reads(), 1);
        assert!(harness.outputs.captures().is_empty());
        assert!(harness.outputs.events().is_empty());

        harness.clipboard.set_text(b"later", Some(5));
        harness.mailbox.request_change();
        assert_eq!(harness.step(), Step::Handled);

        let captures = harness.outputs.captures();
        assert_eq!(captures.len(), 1);
        assert_eq!(captures[0].display_text(), "later");
        assert_eq!(
            harness.outputs.events(),
            vec![Event::QueueCapture("later".to_owned()), Event::Wake]
        );
        assert_eq!(harness.step(), Step::Idle);
    }

    #[test]
    fn a_panicking_observation_open_is_retried_and_the_owner_keeps_working() {
        let mut harness = Harness::new();
        harness.clipboard.set_text(b"after", Some(4));
        harness.clipboard.panic_next_open();
        harness.mailbox.request_change();

        assert_eq!(harness.step(), Step::Handled);

        assert_eq!(harness.clipboard.read_opens(), 1);
        assert_eq!(harness.clipboard.sequence_reads(), 0);
        assert!(harness.outputs.captures().is_empty());
        assert!(harness.outputs.events().is_empty());

        harness.advance(Duration::from_millis(250));
        assert_eq!(harness.step(), Step::Handled);

        assert_eq!(harness.clipboard.read_opens(), 2);
        let captures = harness.outputs.captures();
        assert_eq!(captures.len(), 1);
        assert_eq!(captures[0].display_text(), "after");
        assert_eq!(
            harness.outputs.events(),
            vec![Event::QueueCapture("after".to_owned()), Event::Wake]
        );
        assert_eq!(harness.step(), Step::Idle);
    }

    #[test]
    fn a_panicking_sequence_read_is_an_unreadable_observation_and_keeps_the_owner_working() {
        let mut harness = Harness::new();
        harness.clipboard.set_text(b"boom", Some(4));
        harness.clipboard.panic_next_sequence();
        harness.mailbox.request_change();

        assert_eq!(harness.step(), Step::Handled);

        assert_eq!(harness.clipboard.read_opens(), 1);
        assert_eq!(harness.clipboard.sequence_reads(), 1);
        assert_eq!(harness.clipboard.descriptor_reads(), 0);
        assert!(harness.outputs.captures().is_empty());
        assert!(harness.outputs.events().is_empty());

        harness.clipboard.set_text(b"later", Some(5));
        harness.mailbox.request_change();
        assert_eq!(harness.step(), Step::Handled);

        let captures = harness.outputs.captures();
        assert_eq!(captures.len(), 1);
        assert_eq!(captures[0].display_text(), "later");
        assert_eq!(
            harness.outputs.events(),
            vec![Event::QueueCapture("later".to_owned()), Event::Wake]
        );
        assert_eq!(harness.step(), Step::Idle);
    }

    #[test]
    fn a_finished_restore_clears_outstanding_write_accounting() {
        let mut harness = Harness::new();
        harness
            .mailbox
            .write(CapturedContent::text("restore"))
            .expect("the owner is alive");
        assert_eq!(harness.mailbox.outstanding_writes(), 1);

        assert_eq!(harness.step(), Step::Handled);

        assert_eq!(harness.mailbox.outstanding_writes(), 0);
    }

    #[test]
    fn a_panicking_restore_clears_outstanding_write_accounting() {
        let mut harness = Harness::new();
        harness.clipboard.panic_set(CF_UNICODETEXT);
        harness
            .mailbox
            .write(CapturedContent::text("restore"))
            .expect("the owner is alive");
        assert_eq!(harness.mailbox.outstanding_writes(), 1);

        assert_eq!(harness.step(), Step::Handled);

        assert_eq!(harness.mailbox.outstanding_writes(), 0);
        assert_eq!(
            harness.outputs.events(),
            vec![Event::QueueOutcome(RestoreOutcome::Rejected), Event::Wake]
        );
    }

    #[test]
    fn a_failed_outcome_queue_clears_outstanding_write_accounting() {
        let mut harness = Harness::new();
        harness.outputs.fail_outcome_queue();
        harness
            .mailbox
            .write(CapturedContent::text("restore"))
            .expect("the owner is alive");
        assert_eq!(harness.mailbox.outstanding_writes(), 1);

        assert_eq!(harness.step(), Step::Handled);

        assert_eq!(harness.mailbox.outstanding_writes(), 0);
        assert_eq!(
            harness.outputs.events(),
            vec![Event::QueueOutcome(RestoreOutcome::Accepted)]
        );
    }

    #[test]
    fn a_panicking_restore_closes_the_clipboard_rejects_once_and_leaves_the_owner_working() {
        let mut harness = Harness::new();
        harness.clipboard.panic_set(CF_UNICODETEXT);
        harness
            .mailbox
            .write(two_format_capture())
            .expect("the owner is alive");

        assert_eq!(harness.step(), Step::Handled);

        assert_eq!(
            harness.clipboard.write_calls(),
            vec![
                WriteCall::Open,
                WriteCall::Empty,
                WriteCall::Set {
                    format_id: CF_TEXT,
                    bytes: b"first".to_vec(),
                },
                WriteCall::Set {
                    format_id: CF_UNICODETEXT,
                    bytes: utf16_nul("second"),
                },
                WriteCall::Close,
            ]
        );
        assert_eq!(
            harness.outputs.events(),
            vec![Event::QueueOutcome(RestoreOutcome::Rejected), Event::Wake]
        );

        harness
            .mailbox
            .write(CapturedContent::text("after"))
            .expect("the owner is alive");
        assert_eq!(harness.step(), Step::Handled);

        assert_eq!(
            harness.outputs.events(),
            vec![
                Event::QueueOutcome(RestoreOutcome::Rejected),
                Event::Wake,
                Event::QueueOutcome(RestoreOutcome::Accepted),
                Event::Wake,
            ]
        );
        assert_eq!(
            harness.clipboard.write_calls(),
            vec![
                WriteCall::Open,
                WriteCall::Empty,
                WriteCall::Set {
                    format_id: CF_TEXT,
                    bytes: b"first".to_vec(),
                },
                WriteCall::Set {
                    format_id: CF_UNICODETEXT,
                    bytes: utf16_nul("second"),
                },
                WriteCall::Close,
                WriteCall::Open,
                WriteCall::Empty,
                WriteCall::Set {
                    format_id: CF_UNICODETEXT,
                    bytes: utf16_nul("after"),
                },
                WriteCall::Sequence,
                WriteCall::Close,
            ]
        );
        assert_eq!(harness.step(), Step::Idle);
    }

    #[test]
    fn an_initial_sequence_is_recorded_as_handled_before_the_first_observation() {
        let mut harness = Harness::with_initial_sequence(Some(5));
        harness.clipboard.set_text(b"before launch", Some(5));
        harness.mailbox.request_change();

        assert_eq!(harness.step(), Step::Handled);

        assert_eq!(harness.clipboard.sequence_reads(), 1);
        assert_eq!(harness.clipboard.descriptor_reads(), 0);
        assert!(harness.outputs.captures().is_empty());
        assert!(harness.outputs.events().is_empty());

        harness.clipboard.set_text(b"after launch", Some(6));
        harness.mailbox.request_change();
        assert_eq!(harness.step(), Step::Handled);

        let captures = harness.outputs.captures();
        assert_eq!(captures.len(), 1);
        assert_eq!(captures[0].display_text(), "after launch");
        assert_eq!(
            harness.outputs.events(),
            vec![Event::QueueCapture("after launch".to_owned()), Event::Wake,]
        );
    }

    #[test]
    fn a_stale_handled_sequence_does_not_consume_the_armed_expectation() {
        let mut harness = Harness::new();
        harness.clipboard.set_text(b"initial", Some(5));
        harness.mailbox.request_change();
        assert_eq!(harness.step(), Step::Handled);
        assert_eq!(harness.outputs.captures().len(), 1);
        let descriptor_reads = harness.clipboard.descriptor_reads();
        let block_reads = harness.clipboard.block_reads();
        let events = harness.outputs.events();

        harness
            .mailbox
            .write(CapturedContent::text("restored"))
            .expect("the owner is alive");
        assert_eq!(harness.step(), Step::Handled);
        let events_after_restore = harness.outputs.events();
        assert_ne!(events_after_restore, events);

        harness.clipboard.set_text(b"initial", Some(5));
        harness.mailbox.request_change();
        assert_eq!(harness.step(), Step::Handled);
        assert_eq!(harness.clipboard.descriptor_reads(), descriptor_reads);
        assert_eq!(harness.clipboard.block_reads(), block_reads);
        assert_eq!(harness.outputs.events(), events_after_restore);

        let restored = utf16_nul("restored");
        harness
            .clipboard
            .set_formats(&[(CF_UNICODETEXT, Some(restored.as_slice()))], Some(6));
        harness.mailbox.request_change();
        assert_eq!(harness.step(), Step::Handled);
        assert_eq!(harness.clipboard.descriptor_reads(), descriptor_reads);
        assert_eq!(harness.clipboard.block_reads(), block_reads);
        assert_eq!(harness.outputs.captures().len(), 1);
        assert_eq!(harness.outputs.events(), events_after_restore);
    }
}
