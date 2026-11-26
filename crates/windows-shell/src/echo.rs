//! Platform-independent decision logic for self-write echo suppression.
//!
//! The OS thread supplies clipboard text and sequence numbers; this module
//! decides whether a change is our own write or a capture for core policy.

use rappel_core::ClipboardWrite;

/// Clipboard sequence number when `GetClipboardSequenceNumber` reports one.
pub(crate) type Sequence = Option<u32>;

/// What the clipboard owner does with one clipboard-change notification.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) enum Observation {
    /// The change is the echo of a guarded self-write; promotion already happened.
    Echo,
    /// Text to hand to core capture.
    Capture(String),
    /// No usable text on the clipboard.
    Ignored,
}

#[derive(Clone, Debug)]
struct ExpectedEcho {
    text: String,
    sequence: Sequence,
}

/// One-shot expectation of the echo of the most recent guarded write.
#[derive(Debug, Default)]
pub(crate) struct EchoGuard {
    expected: Option<ExpectedEcho>,
}

impl EchoGuard {
    pub(crate) fn new() -> Self {
        Self::default()
    }

    /// Records the write that may produce the next echo.
    ///
    /// A capturable write changes neither the guard nor the expectation: its
    /// text is meant to be captured, and any guarded write still pending must
    /// keep its expectation for exactly one notification.
    pub(crate) fn write(
        &mut self,
        kind: ClipboardWrite,
        text: &str,
        before: Sequence,
        after: Sequence,
    ) {
        match kind {
            ClipboardWrite::Capturable => {}
            ClipboardWrite::Guarded => {
                // Without a sequence on both sides there is no way to tell our
                // echo from a later identical copy, so stay disarmed. Core
                // dedup against the head already suppresses the echo itself.
                if before.is_none() || after.is_none() || before == after {
                    self.expected = None;
                    return;
                }
                self.expected = Some(ExpectedEcho {
                    text: text.to_owned(),
                    sequence: after,
                });
            }
        }
    }

    /// Drops the expectation of a guarded write that never reached the clipboard.
    pub(crate) fn write_failed(&mut self, kind: ClipboardWrite) {
        if kind == ClipboardWrite::Guarded {
            self.expected = None;
        }
    }

    /// Consumes the expectation, if any, and classifies one clipboard change.
    pub(crate) fn observe(&mut self, text: Option<String>, sequence: Sequence) -> Observation {
        let expected = self.expected.take();
        let Some(text) = text.filter(|text| !text.is_empty()) else {
            return Observation::Ignored;
        };

        let is_echo =
            expected.is_some_and(|expected| expected.text == text && expected.sequence == sequence);
        if is_echo {
            Observation::Echo
        } else {
            Observation::Capture(text)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn arm(guard: &mut EchoGuard, text: &str, before: Option<u32>, after: Option<u32>) {
        guard.write(ClipboardWrite::Guarded, text, before, after);
    }

    #[test]
    fn guarded_echo_is_suppressed_once() {
        let mut guard = EchoGuard::new();
        arm(&mut guard, "alpha", Some(1), Some(2));

        assert_eq!(
            guard.observe(Some("alpha".into()), Some(2)),
            Observation::Echo
        );
        assert_eq!(
            guard.observe(Some("alpha".into()), Some(2)),
            Observation::Capture("alpha".into())
        );
    }

    #[test]
    fn capturable_write_does_not_disarm_a_pending_guard() {
        let mut guard = EchoGuard::new();
        arm(&mut guard, "alpha", Some(1), Some(2));
        guard.write(ClipboardWrite::Capturable, "beta", Some(2), Some(3));

        assert_eq!(
            guard.observe(Some("alpha".into()), Some(2)),
            Observation::Echo
        );
        assert_eq!(
            guard.observe(Some("beta".into()), Some(3)),
            Observation::Capture("beta".into())
        );
    }

    #[test]
    fn capturable_write_never_arms_a_guard() {
        let mut guard = EchoGuard::new();
        guard.write(ClipboardWrite::Capturable, "beta", Some(2), Some(3));

        assert_eq!(
            guard.observe(Some("beta".into()), Some(3)),
            Observation::Capture("beta".into())
        );
    }

    #[test]
    fn guard_miss_is_captured_and_consumed() {
        let mut guard = EchoGuard::new();
        arm(&mut guard, "alpha", Some(1), Some(2));

        assert_eq!(
            guard.observe(Some("beta".into()), Some(3)),
            Observation::Capture("beta".into())
        );
        assert_eq!(
            guard.observe(Some("alpha".into()), Some(4)),
            Observation::Capture("alpha".into())
        );
    }

    #[test]
    fn same_text_after_a_new_sequence_is_a_capture() {
        let mut guard = EchoGuard::new();
        arm(&mut guard, "alpha", Some(1), Some(2));

        assert_eq!(
            guard.observe(Some("alpha".into()), Some(3)),
            Observation::Capture("alpha".into())
        );
    }

    #[test]
    fn non_text_change_consumes_the_guard() {
        let mut guard = EchoGuard::new();
        arm(&mut guard, "alpha", Some(1), Some(2));

        assert_eq!(guard.observe(None, Some(3)), Observation::Ignored);
        assert_eq!(
            guard.observe(Some("alpha".into()), Some(4)),
            Observation::Capture("alpha".into())
        );
    }

    #[test]
    fn empty_text_is_ignored_but_consumes_the_guard() {
        let mut guard = EchoGuard::new();
        arm(&mut guard, "alpha", Some(1), Some(2));

        assert_eq!(
            guard.observe(Some(String::new()), Some(3)),
            Observation::Ignored
        );
        assert_eq!(
            guard.observe(Some("alpha".into()), Some(4)),
            Observation::Capture("alpha".into())
        );
    }

    #[test]
    fn write_without_sequence_change_clears_the_guard() {
        let mut guard = EchoGuard::new();
        arm(&mut guard, "alpha", Some(1), Some(2));
        arm(&mut guard, "beta", Some(7), Some(7));

        assert_eq!(
            guard.observe(Some("beta".into()), Some(7)),
            Observation::Capture("beta".into())
        );
    }

    #[test]
    fn a_failed_guarded_write_clears_the_guard() {
        let mut guard = EchoGuard::new();
        arm(&mut guard, "alpha", Some(1), Some(2));
        guard.write_failed(ClipboardWrite::Guarded);

        assert_eq!(
            guard.observe(Some("alpha".into()), Some(2)),
            Observation::Capture("alpha".into())
        );
    }

    #[test]
    fn a_failed_capturable_write_leaves_a_pending_guard_intact() {
        let mut guard = EchoGuard::new();
        arm(&mut guard, "alpha", Some(1), Some(2));
        guard.write_failed(ClipboardWrite::Capturable);

        assert_eq!(
            guard.observe(Some("alpha".into()), Some(2)),
            Observation::Echo
        );
    }

    #[test]
    fn unavailable_sequence_numbers_leave_the_guard_disarmed() {
        let mut guard = EchoGuard::new();
        arm(&mut guard, "alpha", None, None);

        // The echo falls through to core capture, whose head dedup drops it.
        assert_eq!(
            guard.observe(Some("alpha".into()), None),
            Observation::Capture("alpha".into())
        );
        // A later identical copy must not be swallowed as an echo.
        assert_eq!(
            guard.observe(Some("alpha".into()), Some(9)),
            Observation::Capture("alpha".into())
        );
    }

    #[test]
    fn a_newer_guarded_write_replaces_the_older_expectation() {
        let mut guard = EchoGuard::new();
        arm(&mut guard, "alpha", Some(1), Some(2));
        arm(&mut guard, "beta", Some(2), Some(3));

        assert_eq!(
            guard.observe(Some("beta".into()), Some(3)),
            Observation::Echo
        );
        assert_eq!(
            guard.observe(Some("alpha".into()), Some(4)),
            Observation::Capture("alpha".into())
        );
    }
}
