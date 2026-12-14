//! Platform-independent restore executor for the Windows shell.
//!
//! The clipboard owner thread supplies one capture and the clipboard port it
//! writes through; this module replays the capture's retained Representations
//! and arms the echo guard for exactly the formats it wrote. It has no
//! `windows` imports and is unit-tested on Linux.

use std::sync::Arc;

use rappel_core::CapturedContent;

use crate::capture_policy::{WriteOp, restore_plan};
use crate::echo::{EchoGuard, Sequence};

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

/// Restores one capture's retained Representations and arms the echo guard.
///
/// A capture that plans nothing performs no clipboard call and clears any stale
/// expectation. Otherwise the clipboard is opened and emptied once, then every
/// planned write is attempted in recorded order; a failed write is recorded
/// without stopping later ones. The sequence is sampled before close, and the
/// guard is armed after close with exactly the formats that were written, so a
/// partial restore still suppresses its own echo.
pub(crate) fn execute(
    content: &CapturedContent,
    guard: &mut EchoGuard,
    clipboard: &mut impl ClipboardWrite,
) -> Vec<RestoreFailure> {
    let plan = restore_plan(content);
    if plan.is_empty() {
        #[cfg(target_os = "windows")]
        tracing::error!(
            restorable = content.is_restorable(),
            formats = content.format_count(),
            "diagnostic restore: nothing was planned"
        );
        guard.write_failed();
        return Vec::new();
    }

    #[cfg(target_os = "windows")]
    for WriteOp::Set { format_id, bytes } in &plan {
        tracing::error!(
            format_id = *format_id,
            bytes = bytes.len(),
            "diagnostic restore: planned write"
        );
    }

    if !clipboard.open() {
        guard.write_failed();
        #[cfg(target_os = "windows")]
        tracing::error!(
            "diagnostic restore: the clipboard could not be opened, so the guard stays unarmed"
        );
        return vec![RestoreFailure::Open];
    }

    let mut failures = Vec::new();
    if !clipboard.empty() {
        failures.push(RestoreFailure::Empty);
        close(clipboard, &mut failures);
        guard.write_failed();
        #[cfg(target_os = "windows")]
        tracing::error!(
            "diagnostic restore: the clipboard could not be emptied, so the guard stays unarmed"
        );
        return failures;
    }

    let mut written: Vec<(u32, Arc<[u8]>)> = Vec::new();
    #[cfg(target_os = "windows")]
    // Diagnostic instrumentation: attempts are collected while the clipboard is
    // open and written to the log only after it is closed, so logging never
    // lengthens the time another process cannot open the clipboard.
    let mut attempts: Vec<(u32, usize, bool)> = Vec::new();
    for WriteOp::Set { format_id, bytes } in plan {
        let succeeded = clipboard.set(format_id, &bytes);
        #[cfg(target_os = "windows")]
        attempts.push((format_id, bytes.len(), succeeded));
        if succeeded {
            written.push((format_id, Arc::clone(&bytes)));
        } else {
            failures.push(RestoreFailure::Set(format_id));
        }
    }

    // The sequence is sampled while the clipboard is still open, and only when
    // something was written, since nothing else can echo.
    let sequence = if written.is_empty() {
        None
    } else {
        Some(clipboard.sequence())
    };
    close(clipboard, &mut failures);
    #[cfg(target_os = "windows")]
    for (format_id, bytes, succeeded) in attempts {
        tracing::error!(
            format_id = format_id,
            bytes = bytes,
            written = succeeded,
            "diagnostic restore: set attempt"
        );
    }
    match sequence {
        Some(sequence) => {
            #[cfg(target_os = "windows")]
            tracing::error!(
                sequence = ?sequence,
                armed = written.len(),
                "diagnostic restore: guard armed"
            );
            guard.arm(sequence, &written)
        }
        None => {
            #[cfg(target_os = "windows")]
            tracing::error!(
                "diagnostic restore: no format was written, so the guard stays unarmed"
            );
            guard.write_failed()
        }
    }
    failures
}

/// Closes the clipboard, recording a failed release.
fn close(clipboard: &mut impl ClipboardWrite, failures: &mut Vec<RestoreFailure>) {
    if !clipboard.close() {
        failures.push(RestoreFailure::Close);
    }
}

#[cfg(test)]
mod tests {
    use rappel_core::{Bundle, ContentFingerprint, Kind, Representation};

    use super::*;
    use crate::echo::Verdict;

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

    /// A Kind Other capture of the given formats, restorable unless the formats
    /// are only markers or context.
    fn content(formats: &[(u32, Option<&[u8]>)]) -> CapturedContent {
        let representations = formats
            .iter()
            .map(|(id, bytes)| {
                Representation::new(
                    *id,
                    format!("format-{id}"),
                    bytes.map(|bytes| bytes.len() as u64),
                    bytes.map(Arc::from),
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
            Bundle::new(vec![Representation::new(
                PNG,
                "Clipboard Viewer Ignore",
                Some(6),
                Some(Arc::from(&b"marker"[..])),
            )]),
            None,
            ContentFingerprint::of_display_text("display"),
        )
    }

    fn written(formats: &[(u32, &[u8])]) -> Vec<(u32, Arc<[u8]>)> {
        formats
            .iter()
            .map(|(id, bytes)| (*id, Arc::from(*bytes)))
            .collect()
    }

    fn execute_onto(
        content: &CapturedContent,
        clipboard: &mut FakeClipboard,
    ) -> (Vec<RestoreFailure>, EchoGuard) {
        let mut guard = EchoGuard::new();
        let failures = execute(content, &mut guard, clipboard);
        (failures, guard)
    }

    #[test]
    fn a_view_only_capture_performs_no_clipboard_call_and_arms_nothing() {
        let content = marker_only();
        let mut clipboard = FakeClipboard::new(Some(7));
        let mut guard = EchoGuard::new();
        guard.arm(Some(7), &written(&[(PNG, b"marker")]));

        let failures = execute(&content, &mut guard, &mut clipboard);

        assert!(failures.is_empty());
        assert_eq!(clipboard.calls, Vec::new());
        assert_eq!(guard.observe(Some(7), Some(&content)), Verdict::Accept);
    }

    #[test]
    fn a_restorable_capture_writes_every_planned_format_then_arms_the_guard() {
        let capture = content(&[(TEXT, Some(b"alpha")), (IMAGE, Some(b"an image"))]);
        let mut clipboard = FakeClipboard::new(Some(7));

        let (failures, mut guard) = execute_onto(&capture, &mut clipboard);

        assert!(failures.is_empty());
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
    fn a_failed_set_is_reported_and_only_the_written_subset_is_armed() {
        let capture = content(&[(TEXT, Some(b"alpha")), (IMAGE, Some(b"an image"))]);
        let mut clipboard = FakeClipboard::failing_set(IMAGE, None);

        let (failures, mut guard) = execute_onto(&capture, &mut clipboard);

        assert_eq!(failures, vec![RestoreFailure::Set(IMAGE)]);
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

        let (failures, _) = execute_onto(&capture, &mut clipboard);

        assert_eq!(
            failures,
            vec![RestoreFailure::Set(TEXT), RestoreFailure::Set(IMAGE),]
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
    fn a_restore_that_wrote_no_format_arms_nothing() {
        let capture = content(&[(TEXT, Some(b"alpha")), (IMAGE, Some(b"an image"))]);
        let mut clipboard = FakeClipboard::new(Some(7));
        clipboard.failing_sets = vec![TEXT, IMAGE];

        let (_, mut guard) = execute_onto(&capture, &mut clipboard);

        assert_eq!(guard.observe(Some(7), Some(&capture)), Verdict::Accept);
    }

    #[test]
    fn an_open_failure_is_reported_and_stops_the_restore() {
        let capture = content(&[(TEXT, Some(b"alpha")), (IMAGE, Some(b"an image"))]);
        let mut clipboard = FakeClipboard::failing_open(Some(7));
        let mut guard = EchoGuard::new();
        guard.arm(Some(7), &written(&[(TEXT, b"alpha")]));

        let failures = execute(&capture, &mut guard, &mut clipboard);

        assert_eq!(failures, vec![RestoreFailure::Open]);
        assert_eq!(clipboard.calls, vec![Call::Open]);
        assert_eq!(guard.observe(Some(7), Some(&capture)), Verdict::Accept);
    }

    #[test]
    fn an_empty_failure_is_reported_without_writing_a_format() {
        let capture = content(&[(TEXT, Some(b"alpha")), (IMAGE, Some(b"an image"))]);
        let mut clipboard = FakeClipboard::failing_empty(Some(7));
        let mut guard = EchoGuard::new();
        guard.arm(Some(7), &written(&[(TEXT, b"alpha")]));

        let failures = execute(&capture, &mut guard, &mut clipboard);

        assert_eq!(failures, vec![RestoreFailure::Empty]);
        assert_eq!(clipboard.calls, vec![Call::Open, Call::Empty, Call::Close]);
        assert_eq!(guard.observe(Some(7), Some(&capture)), Verdict::Accept);
    }

    #[test]
    fn a_close_failure_is_reported_but_the_written_formats_are_still_armed() {
        let capture = content(&[(TEXT, Some(b"alpha"))]);
        let mut clipboard = FakeClipboard::failing_close(Some(7));

        let (failures, mut guard) = execute_onto(&capture, &mut clipboard);

        assert_eq!(failures, vec![RestoreFailure::Close]);
        assert_eq!(guard.observe(Some(8), Some(&capture)), Verdict::Accept);

        let mut same = FakeClipboard::failing_close(Some(7));
        let (_, mut guard) = execute_onto(&capture, &mut same);
        assert_eq!(guard.observe(Some(7), Some(&capture)), Verdict::Echo);
    }

    #[test]
    fn an_empty_and_close_failure_are_both_reported() {
        let capture = content(&[(TEXT, Some(b"alpha"))]);
        let mut clipboard = FakeClipboard::failing_empty(Some(7));
        clipboard.close_fails = true;

        let (failures, mut guard) = execute_onto(&capture, &mut clipboard);

        assert_eq!(failures, vec![RestoreFailure::Empty, RestoreFailure::Close]);
        assert_eq!(clipboard.calls, vec![Call::Open, Call::Empty, Call::Close]);
        assert_eq!(guard.observe(Some(7), Some(&capture)), Verdict::Accept);
    }
}
