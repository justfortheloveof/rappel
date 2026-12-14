//! Platform-independent decision logic for self-write echo suppression.
//!
//! The OS thread supplies one capture together with the sequence number it was
//! read under; this module decides whether that change is our own write or a
//! capture for core policy. Two rules apply in order: an available sequence is
//! authoritative on its own, and only when a sequence is unavailable does the
//! guard fall back to comparing the formats it wrote with the formats the
//! observation carries. Display text and fingerprints are never compared.

use std::sync::Arc;

use rappel_core::CapturedContent;

/// Clipboard sequence number when `GetClipboardSequenceNumber` reports one.
pub(crate) type Sequence = Option<u32>;

/// What one clipboard-change observation means for the echo guard.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Verdict {
    /// The change is the echo of our own write; promotion already happened.
    Echo,
    /// A genuine capture to hand to core.
    Accept,
    /// The observation carried no usable content.
    Ignored,
}

/// The post-write state one observation is judged against.
#[derive(Debug)]
struct ExpectedEcho {
    sequence: Sequence,
    written: Vec<(u32, Arc<[u8]>)>,
}

/// One-shot expectation of the echo of the most recent write.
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
    /// The written subset is kept as `Arc` clones of the Representation bytes,
    /// never as copies: the same buffer is shared with the Entry and the write.
    /// An empty write arms nothing, because nothing an echo could echo exists.
    pub(crate) fn arm(&mut self, sequence: Sequence, written: &[(u32, Arc<[u8]>)]) {
        if written.is_empty() {
            self.expected = None;
            return;
        }
        self.expected = Some(ExpectedEcho {
            sequence,
            written: written
                .iter()
                .map(|(format_id, bytes)| (*format_id, Arc::clone(bytes)))
                .collect(),
        });
    }

    /// Drops the expectation of a write that never reached the clipboard.
    pub(crate) fn write_failed(&mut self) {
        self.expected = None;
    }

    /// Consumes the expectation, if any, and classifies one clipboard change.
    ///
    /// The expectation is one-shot: every observation takes it, whether or not
    /// the verdict is an echo.
    pub(crate) fn observe(
        &mut self,
        sequence: Sequence,
        content: Option<&CapturedContent>,
    ) -> Verdict {
        let expected = self.expected.take();
        let Some(content) = content else {
            return Verdict::Ignored;
        };
        let Some(expected) = expected else {
            return Verdict::Accept;
        };

        // Rule 1: an available sequence decides on its own, so formats the OS
        // adds cannot turn our own write into a capture, and identical bytes
        // under a new sequence are a genuine copy.
        if let (Some(armed), Some(observed)) = (expected.sequence, sequence) {
            return if armed == observed {
                Verdict::Echo
            } else {
                Verdict::Accept
            };
        }

        // Rule 2: with a sequence unavailable on either side, the written
        // subset itself has to reappear.
        let observed = Self::observed(content);
        let is_echo = expected.written.iter().all(|(format_id, bytes)| {
            observed.iter().any(|&(observed_id, observed_bytes)| {
                observed_id == *format_id && observed_bytes == &bytes[..]
            })
        });
        if is_echo {
            Verdict::Echo
        } else {
            Verdict::Accept
        }
    }

    /// One entry per Representation that carries bytes, in recorded order.
    fn observed(content: &CapturedContent) -> Vec<(u32, &[u8])> {
        content
            .bundle()
            .iter()
            .filter_map(|representation| {
                representation
                    .bytes()
                    .map(|bytes| (representation.format_id(), bytes.as_ref()))
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use rappel_core::{Bundle, CapturedContent, ContentFingerprint, Kind, Representation};

    use super::*;

    /// Plain text, the format a Kind Text write always offers.
    const TEXT: u32 = 13;
    /// An image format, to stand in for a format the OS adds on its own.
    const IMAGE: u32 = 8;

    fn written(formats: &[(u32, &[u8])]) -> Vec<(u32, Arc<[u8]>)> {
        formats
            .iter()
            .map(|(id, bytes)| (*id, Arc::from(*bytes)))
            .collect()
    }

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

    #[test]
    fn the_armed_sequence_suppresses_without_comparing_content() {
        let mut guard = EchoGuard::new();
        guard.arm(Some(7), &written(&[(TEXT, b"written")]));

        let observation = content(&[(TEXT, Some(b"something else")), (IMAGE, Some(b"an image"))]);

        assert_eq!(guard.observe(Some(7), Some(&observation)), Verdict::Echo);
    }

    #[test]
    fn the_fallback_suppresses_when_every_written_format_reappears() {
        let mut guard = EchoGuard::new();
        guard.arm(None, &written(&[(TEXT, b"alpha"), (IMAGE, b"an image")]));

        let observation = content(&[
            (IMAGE, Some(b"an image")),
            (TEXT, Some(b"alpha")),
            (99, Some(b"extra")),
        ]);

        assert_eq!(guard.observe(None, Some(&observation)), Verdict::Echo);
    }

    #[test]
    fn the_fallback_suppresses_when_the_observation_has_no_sequence() {
        let mut guard = EchoGuard::new();
        guard.arm(Some(7), &written(&[(TEXT, b"alpha")]));

        let observation = content(&[(TEXT, Some(b"alpha"))]);

        assert_eq!(guard.observe(None, Some(&observation)), Verdict::Echo);
    }

    #[test]
    fn the_fallback_suppresses_when_the_write_had_no_sequence() {
        let mut guard = EchoGuard::new();
        guard.arm(None, &written(&[(TEXT, b"alpha")]));

        let observation = content(&[(TEXT, Some(b"alpha"))]);

        assert_eq!(guard.observe(Some(8), Some(&observation)), Verdict::Echo);
    }

    #[test]
    fn a_different_sequence_with_identical_content_is_a_capture() {
        let mut guard = EchoGuard::new();
        guard.arm(Some(7), &written(&[(TEXT, b"alpha")]));

        let observation = content(&[(TEXT, Some(b"alpha"))]);

        assert_eq!(guard.observe(Some(8), Some(&observation)), Verdict::Accept);
    }

    #[test]
    fn the_projection_keeps_retained_bytes_in_recorded_order() {
        let observation = content(&[(TEXT, Some(b"alpha")), (IMAGE, None), (99, Some(b"extra"))]);

        assert_eq!(
            EchoGuard::observed(&observation),
            vec![(TEXT, b"alpha".as_slice()), (99, b"extra".as_slice())]
        );
    }

    #[test]
    fn the_fallback_rejects_a_byte_mismatch() {
        let mut guard = EchoGuard::new();
        guard.arm(None, &written(&[(TEXT, b"alpha"), (IMAGE, b"an image")]));

        let observation = content(&[(TEXT, Some(b"alpha!")), (IMAGE, Some(b"an image"))]);

        assert_eq!(guard.observe(None, Some(&observation)), Verdict::Accept);
    }

    #[test]
    fn the_fallback_rejects_a_missing_format() {
        let mut guard = EchoGuard::new();
        guard.arm(None, &written(&[(TEXT, b"alpha"), (IMAGE, b"an image")]));

        let observation = content(&[(TEXT, Some(b"alpha"))]);

        assert_eq!(guard.observe(None, Some(&observation)), Verdict::Accept);
    }

    #[test]
    fn a_written_format_observed_without_bytes_is_not_suppressed() {
        let mut guard = EchoGuard::new();
        guard.arm(None, &written(&[(TEXT, b"alpha")]));

        let observation = content(&[(TEXT, None)]);

        assert_eq!(guard.observe(None, Some(&observation)), Verdict::Accept);
    }

    #[test]
    fn a_partial_write_compares_only_the_written_subset() {
        let mut guard = EchoGuard::new();
        // The Entry's large image block was not retained, so only text was written.
        guard.arm(None, &written(&[(TEXT, b"alpha")]));

        let observation = content(&[(TEXT, Some(b"alpha")), (IMAGE, Some(b"an image"))]);

        assert_eq!(guard.observe(None, Some(&observation)), Verdict::Echo);
    }

    #[test]
    fn a_capture_with_no_retained_bytes_is_a_real_capture() {
        let mut guard = EchoGuard::new();
        guard.arm(Some(7), &written(&[(TEXT, b"alpha")]));

        let observation = content(&[(TEXT, None), (IMAGE, None)]);

        assert_eq!(guard.observe(Some(8), Some(&observation)), Verdict::Accept);
    }

    #[test]
    fn a_capture_with_no_retained_bytes_is_accepted_without_an_expectation() {
        let mut guard = EchoGuard::new();

        let observation = content(&[(TEXT, None), (IMAGE, None)]);

        assert_eq!(guard.observe(Some(8), Some(&observation)), Verdict::Accept);
    }

    #[test]
    fn a_capture_that_read_nothing_is_ignored_and_consumes_the_expectation() {
        let mut guard = EchoGuard::new();
        guard.arm(Some(7), &written(&[(TEXT, b"alpha")]));

        assert_eq!(guard.observe(Some(7), None), Verdict::Ignored);

        let observation = content(&[(TEXT, Some(b"alpha"))]);
        assert_eq!(guard.observe(Some(7), Some(&observation)), Verdict::Accept);
    }

    #[test]
    fn a_failed_write_arms_nothing() {
        let mut guard = EchoGuard::new();
        guard.arm(Some(7), &written(&[(TEXT, b"alpha")]));
        guard.write_failed();

        let observation = content(&[(TEXT, Some(b"alpha"))]);

        assert_eq!(guard.observe(Some(7), Some(&observation)), Verdict::Accept);
    }

    #[test]
    fn an_empty_write_arms_nothing() {
        let mut guard = EchoGuard::new();
        guard.arm(Some(7), &written(&[(TEXT, b"alpha")]));
        guard.arm(Some(7), &[]);

        let observation = content(&[(TEXT, Some(b"alpha"))]);

        assert_eq!(guard.observe(Some(7), Some(&observation)), Verdict::Accept);
    }
}
