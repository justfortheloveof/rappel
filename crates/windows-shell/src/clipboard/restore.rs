//! Platform-independent restore executor for the Windows shell.
//!
//! The clipboard owner thread supplies one capture and the clipboard port it
//! writes through; this module replays the capture's retained Representations
//! and updates the echo guard to match exactly what it wrote. It has no
//! `windows` imports and is unit-tested on Linux.

use rappel_core::{CapturedContent, RestoreOutcome};

use super::capture_policy::{WriteOp, restore_plan};
use super::echo::{EchoGuard, Sequence};

/// One clipboard operation that failed during a restore.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum RestoreFailure {
    /// Opening the clipboard for the restore failed.
    Open,
    /// Emptying the clipboard before the restore failed.
    Empty,
    /// Writing one format's block failed; only its native id is carried.
    Set(u32),
    /// Closing the clipboard after the restore failed.
    Close,
}

/// The clipboard operations one restore needs, as the owner thread provides
/// them.
pub(crate) trait ClipboardWrite {
    /// Opens the clipboard, returning whether it is now owned.
    fn open(&mut self) -> bool;

    /// Empties the clipboard's formats, returning whether it is now empty.
    fn empty(&mut self) -> bool;

    /// Places one block under one native format id.
    fn set(&mut self, format_id: u32, bytes: &[u8]) -> bool;

    /// The clipboard sequence number, sampled while the clipboard is open.
    fn sequence(&mut self) -> Sequence;

    /// Closes the clipboard, returning whether the release succeeded.
    fn close(&mut self) -> bool;
}

/// The outcome and failures of one restore, for logging and UI reporting.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct RestoreReport {
    outcome: RestoreOutcome,
    failures: Vec<RestoreFailure>,
}

impl RestoreReport {
    fn new(outcome: RestoreOutcome, failures: Vec<RestoreFailure>) -> Self {
        Self { outcome, failures }
    }

    /// Whether at least one planned write reached the clipboard.
    pub(crate) fn outcome(&self) -> RestoreOutcome {
        self.outcome
    }

    /// Every clipboard operation that failed, in the order attempted.
    pub(crate) fn failures(&self) -> &[RestoreFailure] {
        &self.failures
    }
}

/// Restores one capture's retained Representations and updates the echo guard.
///
/// A restore that never touches the clipboard (an empty plan, open failure, or
/// empty failure) leaves any earlier expectation armed. A restore that empties
/// the clipboard but writes no format clears the expectation and is rejected.
/// Otherwise planned writes are attempted in recorded order without stopping at
/// failures; at least one successful write is accepted even when another write
/// or close fails, samples the sequence before close, and replaces the
/// expectation after close with exactly the written subset.
pub(crate) fn execute(
    content: &CapturedContent,
    guard: &mut EchoGuard,
    clipboard: &mut impl ClipboardWrite,
) -> RestoreReport {
    let plan = restore_plan(content);
    if plan.is_empty() {
        return RestoreReport::new(RestoreOutcome::Rejected, Vec::new());
    }

    if !clipboard.open() {
        return RestoreReport::new(RestoreOutcome::Rejected, vec![RestoreFailure::Open]);
    }

    let mut session = OpenClipboard::new(clipboard);
    let mut failures = Vec::new();
    if !session.empty() {
        failures.push(RestoreFailure::Empty);
        session.close(&mut failures);
        return RestoreReport::new(RestoreOutcome::Rejected, failures);
    }

    let mut written: Vec<(u32, &[u8])> = Vec::new();
    for WriteOp::Set { format_id, bytes } in &plan {
        if session.set(*format_id, bytes.as_ref()) {
            written.push((*format_id, bytes.as_ref()));
        } else {
            failures.push(RestoreFailure::Set(*format_id));
        }
    }

    if written.is_empty() {
        session.close(&mut failures);
        guard.disarm();
        return RestoreReport::new(RestoreOutcome::Rejected, failures);
    }

    // The sequence is sampled while the clipboard is still open.
    let sequence = session.sequence();
    session.close(&mut failures);
    guard.arm(sequence, &written);
    RestoreReport::new(RestoreOutcome::Accepted, failures)
}

/// One open clipboard session for a restore.
///
/// Closing explicitly records a failed release. Dropping without an explicit
/// close closes the clipboard too, so an unwinding write cannot leave it open.
struct OpenClipboard<'a, C: ClipboardWrite> {
    clipboard: &'a mut C,
    open: bool,
}

impl<'a, C: ClipboardWrite> OpenClipboard<'a, C> {
    fn new(clipboard: &'a mut C) -> Self {
        Self {
            clipboard,
            open: true,
        }
    }

    fn empty(&mut self) -> bool {
        self.clipboard.empty()
    }

    fn set(&mut self, format_id: u32, bytes: &[u8]) -> bool {
        self.clipboard.set(format_id, bytes)
    }

    fn sequence(&mut self) -> Sequence {
        self.clipboard.sequence()
    }

    /// Closes the clipboard, recording a failed release.
    fn close(&mut self, failures: &mut Vec<RestoreFailure>) {
        if !self.open {
            return;
        }
        self.open = false;
        if !self.clipboard.close() {
            failures.push(RestoreFailure::Close);
        }
    }
}

impl<C: ClipboardWrite> Drop for OpenClipboard<'_, C> {
    fn drop(&mut self) {
        if self.open {
            self.open = false;
            let _ = self.clipboard.close();
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use rappel_core::{
        Bundle, ContentFingerprint, FormatRole, Kind, Representation, RestoreOutcome,
    };

    use super::super::echo::Verdict;
    use super::*;

    /// Plain text, the format a Kind Text write always offers.
    const TEXT: u32 = 13;
    /// An image format, to stand in for a format the OS adds on its own.
    const IMAGE: u32 = 8;
    /// A registered image format, named so the capture stays restorable.
    const PNG: u32 = 0xC000;

    /// One call the fake clipboard received, in order.
    #[derive(Clone, Debug, Eq, PartialEq)]
    enum Call {
        Open,
        Empty,
        Set { format_id: u32, bytes: Vec<u8> },
        Sequence,
        Close,
    }

    /// An in-memory clipboard recording every call and failing where configured.
    struct FakeClipboard {
        calls: Vec<Call>,
        open_fails: bool,
        empty_fails: bool,
        failing_sets: Vec<u32>,
        panicking_sets: Vec<u32>,
        close_fails: bool,
        sequence: Sequence,
    }

    impl FakeClipboard {
        fn new(sequence: Sequence) -> Self {
            Self {
                calls: Vec::new(),
                open_fails: false,
                empty_fails: false,
                failing_sets: Vec::new(),
                panicking_sets: Vec::new(),
                close_fails: false,
                sequence,
            }
        }

        fn failing_open(sequence: Sequence) -> Self {
            Self {
                open_fails: true,
                ..Self::new(sequence)
            }
        }

        fn failing_empty(sequence: Sequence) -> Self {
            Self {
                empty_fails: true,
                ..Self::new(sequence)
            }
        }

        fn failing_set(format_id: u32, sequence: Sequence) -> Self {
            Self {
                failing_sets: vec![format_id],
                ..Self::new(sequence)
            }
        }

        fn failing_close(sequence: Sequence) -> Self {
            Self {
                close_fails: true,
                ..Self::new(sequence)
            }
        }
    }

    impl ClipboardWrite for FakeClipboard {
        fn open(&mut self) -> bool {
            self.calls.push(Call::Open);
            !self.open_fails
        }

        fn empty(&mut self) -> bool {
            self.calls.push(Call::Empty);
            !self.empty_fails
        }

        fn set(&mut self, format_id: u32, bytes: &[u8]) -> bool {
            self.calls.push(Call::Set {
                format_id,
                bytes: bytes.to_vec(),
            });
            if let Some(index) = self.panicking_sets.iter().position(|id| *id == format_id) {
                self.panicking_sets.remove(index);
                panic!("injected restore write panic");
            }
            !self.failing_sets.contains(&format_id)
        }

        fn sequence(&mut self) -> Sequence {
            self.calls.push(Call::Sequence);
            self.sequence
        }

        fn close(&mut self) -> bool {
            self.calls.push(Call::Close);
            !self.close_fails
        }
    }

    fn set(format_id: u32, bytes: &[u8]) -> Call {
        Call::Set {
            format_id,
            bytes: bytes.to_vec(),
        }
    }

    /// A Kind Other capture whose formats all carry the Content role.
    fn content(formats: &[(u32, Option<&[u8]>)]) -> CapturedContent {
        let representations = formats
            .iter()
            .map(|(id, bytes)| {
                Representation::with_role(
                    *id,
                    format!("format-{id}"),
                    bytes.map(|bytes| bytes.len() as u64),
                    bytes.map(Arc::from),
                    FormatRole::Content,
                )
            })
            .collect();
        CapturedContent::new(
            "display",
            Kind::Other,
            Bundle::new(representations),
            None,
            ContentFingerprint::of_display_text("display"),
        )
    }

    /// A capture whose only retained format is a sensitivity marker.
    fn marker_only() -> CapturedContent {
        CapturedContent::new(
            "display",
            Kind::Other,
            Bundle::new(vec![Representation::with_role(
                PNG,
                "Clipboard Viewer Ignore",
                Some(6),
                Some(Arc::from(&b"marker"[..])),
                FormatRole::Marker,
            )]),
            None,
            ContentFingerprint::of_display_text("display"),
        )
    }

    fn execute_onto(
        content: &CapturedContent,
        clipboard: &mut FakeClipboard,
    ) -> (RestoreReport, EchoGuard) {
        let mut guard = EchoGuard::new();
        let report = execute(content, &mut guard, clipboard);
        (report, guard)
    }

    fn utf16_nul(text: &str) -> Vec<u8> {
        text.encode_utf16()
            .flat_map(|unit| unit.to_le_bytes())
            .chain([0, 0])
            .collect()
    }

    #[test]
    fn an_empty_plan_is_rejected_without_a_clipboard_call_and_preserves_an_expectation() {
        let content = marker_only();
        let mut clipboard = FakeClipboard::new(Some(7));
        let mut guard = EchoGuard::new();
        guard.arm(Some(7), &[(PNG, b"marker")]);

        let report = execute(&content, &mut guard, &mut clipboard);

        assert_eq!(report.outcome(), RestoreOutcome::Rejected);
        assert!(report.failures().is_empty());
        assert_eq!(clipboard.calls, Vec::new());
        assert_eq!(guard.observe(Some(7), Some(&content)), Verdict::Echo);
    }

    #[test]
    fn a_restorable_capture_writes_every_planned_format_then_arms_the_guard() {
        let capture = content(&[(TEXT, Some(b"alpha")), (IMAGE, Some(b"an image"))]);
        let mut clipboard = FakeClipboard::new(Some(7));

        let (report, mut guard) = execute_onto(&capture, &mut clipboard);

        assert_eq!(report.outcome(), RestoreOutcome::Accepted);
        assert!(report.failures().is_empty());
        assert_eq!(
            clipboard.calls,
            vec![
                Call::Open,
                Call::Empty,
                set(TEXT, b"alpha"),
                set(IMAGE, b"an image"),
                Call::Sequence,
                Call::Close,
            ]
        );
        assert_eq!(guard.observe(Some(7), Some(&capture)), Verdict::Echo);

        let mut later = FakeClipboard::new(Some(7));
        let (_, mut guard) = execute_onto(&capture, &mut later);
        assert_eq!(guard.observe(Some(8), Some(&capture)), Verdict::Accept);
    }

    #[test]
    fn a_successful_restore_replaces_an_earlier_expectation_with_its_written_subset_and_sequence() {
        let capture = content(&[(TEXT, Some(b"alpha")), (IMAGE, Some(b"an image"))]);
        let mut clipboard = FakeClipboard::new(Some(9));
        let mut guard = EchoGuard::new();
        guard.arm(Some(7), &[(IMAGE, b"old image")]);

        let report = execute(&capture, &mut guard, &mut clipboard);

        assert_eq!(report.outcome(), RestoreOutcome::Accepted);
        assert!(report.failures().is_empty());
        let observed = content(&[(TEXT, Some(b"alpha"))]);
        assert_eq!(guard.observe(Some(9), Some(&observed)), Verdict::Echo);
        assert_eq!(guard.observe(Some(7), Some(&observed)), Verdict::Accept);
    }

    #[test]
    fn a_successful_restore_replaces_the_armed_subset_without_a_sequence() {
        let capture = content(&[(TEXT, Some(b"alpha")), (IMAGE, Some(b"an image"))]);
        let mut clipboard = FakeClipboard::new(None);
        let mut guard = EchoGuard::new();
        guard.arm(None, &[(IMAGE, b"old image")]);

        let report = execute(&capture, &mut guard, &mut clipboard);

        assert_eq!(report.outcome(), RestoreOutcome::Accepted);
        assert!(report.failures().is_empty());
        let restored = content(&[(TEXT, Some(b"alpha")), (IMAGE, Some(b"an image"))]);
        assert_eq!(guard.observe(None, Some(&restored)), Verdict::Echo);
        let old_only = content(&[(IMAGE, Some(b"old image"))]);
        assert_eq!(guard.observe(None, Some(&old_only)), Verdict::Accept);
    }

    #[test]
    fn a_text_capture_without_retained_text_arms_the_synthesized_unicode_write() {
        let capture = CapturedContent::text("alpha");
        let restored = utf16_nul("alpha");
        let mut clipboard = FakeClipboard::new(None);

        let (report, mut guard) = execute_onto(&capture, &mut clipboard);

        assert_eq!(report.outcome(), RestoreOutcome::Accepted);
        assert!(report.failures().is_empty());
        assert_eq!(
            clipboard.calls,
            vec![
                Call::Open,
                Call::Empty,
                set(TEXT, &restored),
                Call::Sequence,
                Call::Close,
            ]
        );
        let matching = content(&[(TEXT, Some(&restored))]);
        assert_eq!(guard.observe(None, Some(&matching)), Verdict::Echo);
        let mismatch = content(&[(TEXT, Some(&utf16_nul("beta")))]);
        assert_eq!(guard.observe(None, Some(&mismatch)), Verdict::Accept);
    }

    #[test]
    fn a_successful_restore_does_not_pin_restored_bytes_and_still_suppresses_its_echo() {
        let block: Arc<[u8]> = Arc::from(&b"alpha"[..]);
        let capture = CapturedContent::new(
            "display",
            Kind::Other,
            Bundle::new(vec![Representation::with_role(
                TEXT,
                "format-13",
                Some(block.len() as u64),
                Some(Arc::clone(&block)),
                FormatRole::Content,
            )]),
            None,
            ContentFingerprint::of_display_text("display"),
        );
        assert_eq!(Arc::strong_count(&block), 2);
        let mut clipboard = FakeClipboard::new(None);

        let (report, mut guard) = execute_onto(&capture, &mut clipboard);

        assert_eq!(report.outcome(), RestoreOutcome::Accepted);
        drop(capture);
        assert_eq!(Arc::strong_count(&block), 1);
        let restored = content(&[(TEXT, Some(b"alpha"))]);
        assert_eq!(guard.observe(None, Some(&restored)), Verdict::Echo);
    }

    #[test]
    fn a_partial_write_replaces_an_expectation_with_the_written_subset_and_sequence() {
        let capture = content(&[(TEXT, Some(b"alpha")), (IMAGE, Some(b"an image"))]);
        let mut clipboard = FakeClipboard::failing_set(IMAGE, Some(7));
        let mut guard = EchoGuard::new();
        guard.arm(Some(5), &[(IMAGE, b"old image")]);

        let report = execute(&capture, &mut guard, &mut clipboard);

        assert_eq!(report.outcome(), RestoreOutcome::Accepted);
        assert_eq!(report.failures(), &[RestoreFailure::Set(IMAGE)]);
        let text_only = content(&[(TEXT, Some(b"alpha"))]);
        assert_eq!(guard.observe(Some(7), Some(&text_only)), Verdict::Echo);
        assert_eq!(guard.observe(Some(8), Some(&text_only)), Verdict::Accept);
    }

    #[test]
    fn a_partial_restore_replaces_the_armed_subset_without_a_sequence() {
        let capture = content(&[(TEXT, Some(b"alpha")), (IMAGE, Some(b"an image"))]);
        let mut clipboard = FakeClipboard::failing_set(IMAGE, None);
        let mut guard = EchoGuard::new();
        guard.arm(None, &[(IMAGE, b"old image")]);

        let report = execute(&capture, &mut guard, &mut clipboard);

        assert_eq!(report.outcome(), RestoreOutcome::Accepted);
        assert_eq!(report.failures(), &[RestoreFailure::Set(IMAGE)]);
        let text_only = content(&[(TEXT, Some(b"alpha"))]);
        assert_eq!(guard.observe(None, Some(&text_only)), Verdict::Echo);
        let old_only = content(&[(IMAGE, Some(b"old image"))]);
        assert_eq!(guard.observe(None, Some(&old_only)), Verdict::Accept);
    }

    #[test]
    fn a_panicking_write_after_an_earlier_format_closes_the_clipboard() {
        let capture = content(&[(TEXT, Some(b"alpha")), (IMAGE, Some(b"an image"))]);
        let mut clipboard = FakeClipboard::new(Some(7));
        clipboard.panicking_sets = vec![IMAGE];
        let mut guard = EchoGuard::new();

        let panicked = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            execute(&capture, &mut guard, &mut clipboard)
        }));

        assert!(panicked.is_err());
        assert_eq!(
            clipboard.calls,
            vec![
                Call::Open,
                Call::Empty,
                set(TEXT, b"alpha"),
                set(IMAGE, b"an image"),
                Call::Close,
            ]
        );
    }

    #[test]
    fn a_partial_write_with_a_close_failure_is_accepted_and_arms_the_written_subset() {
        let capture = content(&[(TEXT, Some(b"alpha")), (IMAGE, Some(b"an image"))]);
        let mut clipboard = FakeClipboard::failing_set(IMAGE, Some(7));
        clipboard.close_fails = true;
        let mut guard = EchoGuard::new();
        guard.arm(Some(5), &[(IMAGE, b"old image")]);

        let report = execute(&capture, &mut guard, &mut clipboard);

        assert_eq!(report.outcome(), RestoreOutcome::Accepted);
        assert_eq!(
            report.failures(),
            &[RestoreFailure::Set(IMAGE), RestoreFailure::Close]
        );
        assert_eq!(
            clipboard.calls,
            vec![
                Call::Open,
                Call::Empty,
                set(TEXT, b"alpha"),
                set(IMAGE, b"an image"),
                Call::Sequence,
                Call::Close,
            ]
        );
        let text_only = content(&[(TEXT, Some(b"alpha"))]);
        assert_eq!(guard.observe(Some(7), Some(&text_only)), Verdict::Echo);
        assert_eq!(guard.observe(Some(8), Some(&text_only)), Verdict::Accept);
    }

    #[test]
    fn a_failed_set_is_reported_and_only_the_written_subset_is_armed() {
        let capture = content(&[(TEXT, Some(b"alpha")), (IMAGE, Some(b"an image"))]);
        let mut clipboard = FakeClipboard::failing_set(IMAGE, None);

        let (report, mut guard) = execute_onto(&capture, &mut clipboard);

        assert_eq!(report.outcome(), RestoreOutcome::Accepted);
        assert_eq!(report.failures(), &[RestoreFailure::Set(IMAGE)]);
        assert_eq!(
            clipboard.calls,
            vec![
                Call::Open,
                Call::Empty,
                set(TEXT, b"alpha"),
                set(IMAGE, b"an image"),
                Call::Sequence,
                Call::Close,
            ]
        );

        let text_only = content(&[(TEXT, Some(b"alpha"))]);
        assert_eq!(guard.observe(None, Some(&text_only)), Verdict::Echo);

        let mut later = FakeClipboard::failing_set(IMAGE, None);
        let (_, mut guard) = execute_onto(&capture, &mut later);
        let different = content(&[(TEXT, Some(b"omega"))]);
        assert_eq!(guard.observe(None, Some(&different)), Verdict::Accept);
    }

    #[test]
    fn no_sequence_is_read_when_no_format_was_written() {
        let capture = content(&[(TEXT, Some(b"alpha")), (IMAGE, Some(b"an image"))]);
        let mut clipboard = FakeClipboard::new(Some(7));
        clipboard.failing_sets = vec![TEXT, IMAGE];

        let (report, _) = execute_onto(&capture, &mut clipboard);

        assert_eq!(report.outcome(), RestoreOutcome::Rejected);
        assert_eq!(
            report.failures(),
            &[RestoreFailure::Set(TEXT), RestoreFailure::Set(IMAGE)]
        );
        assert_eq!(
            clipboard.calls,
            vec![
                Call::Open,
                Call::Empty,
                set(TEXT, b"alpha"),
                set(IMAGE, b"an image"),
                Call::Close,
            ]
        );
    }

    #[test]
    fn a_restore_that_wrote_no_format_is_rejected_and_clears_an_earlier_expectation() {
        let capture = content(&[(TEXT, Some(b"alpha")), (IMAGE, Some(b"an image"))]);
        let mut clipboard = FakeClipboard::new(Some(7));
        clipboard.failing_sets = vec![TEXT, IMAGE];
        let mut guard = EchoGuard::new();
        guard.arm(Some(7), &[(TEXT, b"alpha")]);

        let report = execute(&capture, &mut guard, &mut clipboard);

        assert_eq!(report.outcome(), RestoreOutcome::Rejected);
        assert_eq!(guard.observe(Some(7), Some(&capture)), Verdict::Accept);
    }

    #[test]
    fn an_open_failure_is_rejected_and_preserves_an_earlier_expectation() {
        let capture = content(&[(TEXT, Some(b"alpha")), (IMAGE, Some(b"an image"))]);
        let mut clipboard = FakeClipboard::failing_open(Some(7));
        let mut guard = EchoGuard::new();
        guard.arm(Some(7), &[(TEXT, b"alpha")]);

        let report = execute(&capture, &mut guard, &mut clipboard);

        assert_eq!(report.outcome(), RestoreOutcome::Rejected);
        assert_eq!(report.failures(), &[RestoreFailure::Open]);
        assert_eq!(clipboard.calls, vec![Call::Open]);
        assert_eq!(guard.observe(Some(7), Some(&capture)), Verdict::Echo);
    }

    #[test]
    fn an_empty_failure_is_rejected_without_writing_a_format_and_preserves_an_expectation() {
        let capture = content(&[(TEXT, Some(b"alpha")), (IMAGE, Some(b"an image"))]);
        let mut clipboard = FakeClipboard::failing_empty(Some(7));
        let mut guard = EchoGuard::new();
        guard.arm(Some(7), &[(TEXT, b"alpha")]);

        let report = execute(&capture, &mut guard, &mut clipboard);

        assert_eq!(report.outcome(), RestoreOutcome::Rejected);
        assert_eq!(report.failures(), &[RestoreFailure::Empty]);
        assert_eq!(clipboard.calls, vec![Call::Open, Call::Empty, Call::Close]);
        assert_eq!(guard.observe(Some(7), Some(&capture)), Verdict::Echo);
    }

    #[test]
    fn a_close_failure_after_a_write_is_accepted_and_still_arms_the_guard() {
        let capture = content(&[(TEXT, Some(b"alpha"))]);
        let mut clipboard = FakeClipboard::failing_close(Some(7));

        let (report, mut guard) = execute_onto(&capture, &mut clipboard);

        assert_eq!(report.outcome(), RestoreOutcome::Accepted);
        assert_eq!(report.failures(), &[RestoreFailure::Close]);
        assert_eq!(guard.observe(Some(8), Some(&capture)), Verdict::Accept);

        let mut same = FakeClipboard::failing_close(Some(7));
        let (_, mut guard) = execute_onto(&capture, &mut same);
        assert_eq!(guard.observe(Some(7), Some(&capture)), Verdict::Echo);
    }

    #[test]
    fn a_close_failure_after_every_write_failed_is_rejected_and_clears_an_expectation() {
        let capture = content(&[(TEXT, Some(b"alpha")), (IMAGE, Some(b"an image"))]);
        let mut clipboard = FakeClipboard::failing_close(Some(7));
        clipboard.failing_sets = vec![TEXT, IMAGE];
        let mut guard = EchoGuard::new();
        guard.arm(Some(7), &[(TEXT, b"alpha")]);

        let report = execute(&capture, &mut guard, &mut clipboard);

        assert_eq!(report.outcome(), RestoreOutcome::Rejected);
        assert_eq!(
            report.failures(),
            &[
                RestoreFailure::Set(TEXT),
                RestoreFailure::Set(IMAGE),
                RestoreFailure::Close,
            ]
        );
        assert_eq!(
            clipboard.calls,
            vec![
                Call::Open,
                Call::Empty,
                set(TEXT, b"alpha"),
                set(IMAGE, b"an image"),
                Call::Close,
            ]
        );
        assert_eq!(guard.observe(Some(7), Some(&capture)), Verdict::Accept);
    }

    #[test]
    fn an_empty_and_close_failure_are_rejected_and_preserve_an_expectation() {
        let capture = content(&[(TEXT, Some(b"alpha"))]);
        let mut clipboard = FakeClipboard::failing_empty(Some(7));
        clipboard.close_fails = true;
        let mut guard = EchoGuard::new();
        guard.arm(Some(7), &[(TEXT, b"alpha")]);

        let report = execute(&capture, &mut guard, &mut clipboard);

        assert_eq!(report.outcome(), RestoreOutcome::Rejected);
        assert_eq!(
            report.failures(),
            &[RestoreFailure::Empty, RestoreFailure::Close]
        );
        assert_eq!(clipboard.calls, vec![Call::Open, Call::Empty, Call::Close]);
        assert_eq!(guard.observe(Some(7), Some(&capture)), Verdict::Echo);
    }
}
