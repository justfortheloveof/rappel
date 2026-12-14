//! Platform-independent decision logic for self-write echo suppression.
//!
//! The OS thread samples one clipboard sequence and, only when no sequence
//! shortcut applies, supplies one capture together with that sequence. This
//! module decides whether the state is our own write, already handled, or a
//! capture for core policy. Expectations stay armed for the clipboard state the
//! write produced until a readable observation of a different state clears
//! them. Two rules apply in order: an available sequence is authoritative on
//! its own, and only when a sequence is unavailable on either side does the
//! guard fall back to comparing compact per-format identities (format id, byte
//! length and a 64-bit digest) of the formats it wrote against those of the
//! observation. The digest is a process-local hash and cannot prove byte
//! equality; without a sequence, content with matching identities is
//! indistinguishable from our own write and stays suppressed. Display text and
//! fingerprints are never compared.

use std::collections::hash_map::DefaultHasher;
use std::hash::Hasher;

use rappel_core::CapturedContent;

/// Clipboard sequence number when `GetClipboardSequenceNumber` reports one.
pub(crate) type Sequence = Option<u32>;

/// What one clipboard observation should do after sampling its sequence.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Probe {
    /// The sequence matches the armed expectation; close without reading.
    Echo,
    /// The sequence was already handled; close without reading again.
    Handled,
    /// No shortcut applies; read the capture and judge it.
    Read,
}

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

/// A process-local 64-bit digest of one Representation's bytes.
///
/// A matching digest is not proof that the bytes are equal.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct Digest(u64);

impl Digest {
    fn of(bytes: &[u8]) -> Self {
        let mut hasher = DefaultHasher::new();
        hasher.write(bytes);
        Self(hasher.finish())
    }
}

/// The compact identity of one written or observed Representation.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct FormatIdentity {
    format_id: u32,
    length: usize,
    digest: Digest,
}

impl FormatIdentity {
    fn from_bytes(format_id: u32, bytes: &[u8]) -> Self {
        Self {
            format_id,
            length: bytes.len(),
            digest: Digest::of(bytes),
        }
    }
}

/// The post-write state one observation is judged against.
///
/// Each written Representation is reduced to a compact identity; no payload
/// bytes or shared pointers are kept.
#[derive(Debug)]
struct ExpectedEcho {
    sequence: Sequence,
    written: Vec<FormatIdentity>,
}

/// Sticky expectation of one write's echo and the last handled sequence.
#[derive(Debug, Default)]
pub(crate) struct EchoGuard {
    expected: Option<ExpectedEcho>,
    last_handled: Sequence,
}

impl EchoGuard {
    pub(crate) fn new() -> Self {
        Self::default()
    }

    /// Records the written subset that may produce the next echo.
    ///
    /// Each written Representation is reduced to its format id, byte length
    /// and digest when armed; no payload bytes or shared pointers are kept. An
    /// empty subset leaves the expectation unchanged; a clipboard emptied
    /// without a successful write clears it through [`Self::disarm`].
    pub(crate) fn arm(&mut self, sequence: Sequence, written: &[(u32, &[u8])]) {
        if written.is_empty() {
            return;
        }
        self.expected = Some(ExpectedEcho {
            sequence,
            written: written
                .iter()
                .map(|&(format_id, bytes)| FormatIdentity::from_bytes(format_id, bytes))
                .collect(),
        });
    }

    /// Clears any earlier expectation because the clipboard was emptied without
    /// leaving a written state that could echo.
    pub(crate) fn disarm(&mut self) {
        self.expected = None;
    }

    /// Classifies one sampled sequence before any content is read.
    ///
    /// The armed expectation is checked first so an echo is never reported as a
    /// plain handled skip after a write.
    pub(crate) fn probe(&self, sequence: Sequence) -> Probe {
        let Some(observed) = sequence else {
            return Probe::Read;
        };
        if self.armed_sequence() == Some(observed) {
            return Probe::Echo;
        }
        if self.last_handled == Some(observed) {
            return Probe::Handled;
        }
        Probe::Read
    }

    /// Records a known sequence from an observation that reached the clipboard
    /// state as handled; a missing sequence records nothing.
    pub(crate) fn record_handled(&mut self, sequence: Sequence) {
        if let Some(observed) = sequence {
            self.last_handled = Some(observed);
        }
    }

    /// Classifies one clipboard change and updates the sticky expectation.
    ///
    /// Echo keeps the expectation armed; Accept clears it. An unreadable
    /// observation keeps it unless both known sequences differ. A known
    /// sequence records the last handled sequence even when nothing was read.
    pub(crate) fn observe(
        &mut self,
        sequence: Sequence,
        content: Option<&CapturedContent>,
    ) -> Verdict {
        self.record_handled(sequence);
        let Some(content) = content else {
            self.settle_unreadable(sequence);
            return Verdict::Ignored;
        };
        let Some(expected) = self.expected.as_ref() else {
            return Verdict::Accept;
        };
        let verdict = Self::judge(expected, sequence, content);
        if verdict == Verdict::Accept {
            self.expected = None;
        }
        verdict
    }

    /// The sequence the armed expectation expects, when it carries one.
    fn armed_sequence(&self) -> Sequence {
        self.expected
            .as_ref()
            .and_then(|expected| expected.sequence)
    }

    /// Clears the expectation only when both sequences are known and differ.
    fn settle_unreadable(&mut self, sequence: Sequence) {
        if let (Some(armed), Some(observed)) = (self.armed_sequence(), sequence)
            && armed != observed
        {
            self.expected = None;
        }
    }

    /// Judges one readable observation against an armed expectation.
    fn judge(expected: &ExpectedEcho, sequence: Sequence, content: &CapturedContent) -> Verdict {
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

        // Rule 2: with a sequence unavailable on either side, every written
        // format has to reappear with a matching identity.
        let observed: Vec<FormatIdentity> = Self::observed(content)
            .into_iter()
            .map(|(format_id, bytes)| FormatIdentity::from_bytes(format_id, bytes))
            .collect();
        let is_echo = expected
            .written
            .iter()
            .all(|written| observed.contains(written));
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

    use rappel_core::{
        Bundle, CapturedContent, ContentFingerprint, FormatRole, Kind, Representation,
    };

    use super::*;

    /// Plain text, the format a Kind Text write always offers.
    const TEXT: u32 = 13;
    /// An image format, to stand in for a format the OS adds on its own.
    const IMAGE: u32 = 8;

    fn written<'a>(formats: &[(u32, &'a [u8])]) -> Vec<(u32, &'a [u8])> {
        formats.iter().map(|&(id, bytes)| (id, bytes)).collect()
    }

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

    fn content_with_reported_size(size: Option<u64>, bytes: &[u8]) -> CapturedContent {
        let representation = Representation::with_role(
            TEXT,
            "format-13",
            size,
            Some(Arc::from(bytes)),
            FormatRole::Content,
        );
        CapturedContent::new(
            "display",
            Kind::Other,
            Bundle::new(vec![representation]),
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
    fn the_fallback_rejects_different_bytes_of_the_same_length() {
        let mut guard = EchoGuard::new();
        guard.arm(None, &written(&[(TEXT, b"alpha")]));

        let observation = content(&[(TEXT, Some(b"alpho"))]);

        assert_eq!(guard.observe(None, Some(&observation)), Verdict::Accept);
    }

    #[test]
    fn the_fallback_uses_byte_lengths_not_reported_sizes() {
        let mut guard = EchoGuard::new();
        guard.arm(None, &written(&[(TEXT, b"alpha")]));

        for size in [None, Some(2), Some(99)] {
            let observation = content_with_reported_size(size, b"alpha");
            assert_eq!(guard.observe(None, Some(&observation)), Verdict::Echo);
        }
    }

    #[test]
    fn the_fallback_matches_repeated_format_ids_against_any_observed_representation() {
        let mut guard = EchoGuard::new();
        guard.arm(None, &written(&[(TEXT, b"alpha"), (TEXT, b"beta")]));
        let observation = content(&[(TEXT, Some(b"beta")), (TEXT, Some(b"alpha"))]);
        assert_eq!(guard.observe(None, Some(&observation)), Verdict::Echo);

        let mut guard = EchoGuard::new();
        guard.arm(None, &written(&[(TEXT, b"alpha"), (TEXT, b"beta")]));
        let incomplete = content(&[(TEXT, Some(b"alpha")), (TEXT, Some(b"alpha"))]);
        assert_eq!(guard.observe(None, Some(&incomplete)), Verdict::Accept);

        let mut guard = EchoGuard::new();
        guard.arm(None, &written(&[(TEXT, b"alpha")]));
        let repeated = content(&[(TEXT, Some(b"beta")), (TEXT, Some(b"alpha"))]);
        assert_eq!(guard.observe(None, Some(&repeated)), Verdict::Echo);
    }

    #[test]
    fn arming_does_not_keep_written_bytes_alive() {
        let block: Arc<[u8]> = Arc::from(&b"alpha"[..]);
        let weak = Arc::downgrade(&block);
        let mut guard = EchoGuard::new();

        guard.arm(None, &[(TEXT, block.as_ref())]);

        drop(block);
        assert!(weak.upgrade().is_none());
        let observation = content(&[(TEXT, Some(b"alpha"))]);
        assert_eq!(guard.observe(None, Some(&observation)), Verdict::Echo);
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
    fn an_unreadable_observation_with_the_same_sequence_keeps_the_expectation() {
        let mut guard = EchoGuard::new();
        guard.arm(Some(7), &written(&[(TEXT, b"alpha")]));

        assert_eq!(guard.observe(Some(7), None), Verdict::Ignored);

        let observation = content(&[(TEXT, Some(b"alpha"))]);
        assert_eq!(guard.observe(Some(7), Some(&observation)), Verdict::Echo);
    }

    #[test]
    fn an_unreadable_observation_at_a_different_sequence_clears_the_expectation() {
        let mut guard = EchoGuard::new();
        guard.arm(Some(7), &written(&[(TEXT, b"alpha")]));

        assert_eq!(guard.observe(Some(8), None), Verdict::Ignored);

        let observation = content(&[(TEXT, Some(b"alpha"))]);
        assert_eq!(guard.observe(Some(7), Some(&observation)), Verdict::Accept);
    }

    #[test]
    fn an_unreadable_observation_without_an_observed_sequence_keeps_the_expectation() {
        let mut guard = EchoGuard::new();
        guard.arm(Some(7), &written(&[(TEXT, b"alpha")]));

        assert_eq!(guard.observe(None, None), Verdict::Ignored);

        let observation = content(&[(TEXT, Some(b"alpha"))]);
        assert_eq!(guard.observe(Some(7), Some(&observation)), Verdict::Echo);
    }

    #[test]
    fn an_unreadable_observation_without_an_armed_sequence_keeps_the_expectation() {
        let mut guard = EchoGuard::new();
        guard.arm(None, &written(&[(TEXT, b"alpha")]));

        assert_eq!(guard.observe(Some(8), None), Verdict::Ignored);

        let observation = content(&[(TEXT, Some(b"alpha"))]);
        assert_eq!(guard.observe(Some(8), Some(&observation)), Verdict::Echo);
    }

    #[test]
    fn an_unreadable_observation_without_an_expectation_is_ignored() {
        let mut guard = EchoGuard::new();

        assert_eq!(guard.observe(Some(8), None), Verdict::Ignored);
        assert_eq!(guard.observe(None, None), Verdict::Ignored);
    }

    #[test]
    fn disarm_clears_an_earlier_expectation() {
        let mut guard = EchoGuard::new();
        guard.arm(Some(7), &written(&[(TEXT, b"alpha")]));
        guard.disarm();

        let observation = content(&[(TEXT, Some(b"alpha"))]);

        assert_eq!(guard.observe(Some(7), Some(&observation)), Verdict::Accept);
    }

    #[test]
    fn an_empty_write_does_not_create_an_expectation() {
        let mut guard = EchoGuard::new();
        guard.arm(Some(7), &[]);

        let observation = content(&[(TEXT, Some(b"alpha"))]);

        assert_eq!(guard.observe(Some(7), Some(&observation)), Verdict::Accept);
    }

    #[test]
    fn an_empty_write_leaves_an_earlier_expectation_armed() {
        let mut guard = EchoGuard::new();
        guard.arm(Some(7), &written(&[(TEXT, b"alpha")]));
        guard.arm(Some(7), &[]);

        let observation = content(&[(TEXT, Some(b"alpha"))]);

        assert_eq!(guard.observe(Some(7), Some(&observation)), Verdict::Echo);
    }

    #[test]
    fn repeated_echoes_keep_the_expectation_armed() {
        let mut guard = EchoGuard::new();
        guard.arm(Some(7), &written(&[(TEXT, b"written")]));
        let first = content(&[(TEXT, Some(b"first echo"))]);
        let second = content(&[(TEXT, Some(b"something else"))]);

        assert_eq!(guard.observe(Some(7), Some(&first)), Verdict::Echo);
        assert_eq!(guard.observe(Some(7), Some(&second)), Verdict::Echo);
        assert_eq!(guard.observe(Some(7), Some(&first)), Verdict::Echo);
    }

    #[test]
    fn a_different_sequence_clears_the_expectation() {
        let mut guard = EchoGuard::new();
        guard.arm(Some(7), &written(&[(TEXT, b"alpha")]));
        let observation = content(&[(TEXT, Some(b"alpha"))]);

        assert_eq!(guard.observe(Some(8), Some(&observation)), Verdict::Accept);
        assert_eq!(guard.observe(Some(7), Some(&observation)), Verdict::Accept);
    }

    #[test]
    fn a_fallback_match_keeps_the_expectation_armed() {
        let mut guard = EchoGuard::new();
        guard.arm(None, &written(&[(TEXT, b"alpha")]));
        let observation = content(&[(TEXT, Some(b"alpha"))]);

        assert_eq!(guard.observe(None, Some(&observation)), Verdict::Echo);
        assert_eq!(guard.observe(None, Some(&observation)), Verdict::Echo);
    }

    #[test]
    fn a_fallback_mismatch_clears_the_expectation() {
        let mut guard = EchoGuard::new();
        guard.arm(None, &written(&[(TEXT, b"alpha")]));
        let mismatch = content(&[(TEXT, Some(b"beta"))]);
        let matching = content(&[(TEXT, Some(b"alpha"))]);

        assert_eq!(guard.observe(None, Some(&mismatch)), Verdict::Accept);
        assert_eq!(guard.observe(None, Some(&matching)), Verdict::Accept);
    }

    #[test]
    fn a_probe_match_with_the_armed_sequence_is_an_echo_and_keeps_the_expectation() {
        let mut guard = EchoGuard::new();
        guard.arm(Some(7), &written(&[(TEXT, b"alpha")]));
        let observation = content(&[(TEXT, Some(b"alpha"))]);

        assert_eq!(guard.probe(Some(7)), Probe::Echo);
        assert_eq!(guard.observe(Some(7), Some(&observation)), Verdict::Echo);
    }

    #[test]
    fn a_probe_match_with_the_handled_sequence_skips() {
        let mut guard = EchoGuard::new();
        let observation = content(&[(TEXT, Some(b"alpha"))]);

        assert_eq!(guard.observe(Some(5), Some(&observation)), Verdict::Accept);
        assert_eq!(guard.probe(Some(5)), Probe::Handled);
    }

    #[test]
    fn a_probe_for_an_unknown_sequence_reads() {
        let guard = EchoGuard::new();

        assert_eq!(guard.probe(Some(5)), Probe::Read);
        assert_eq!(guard.probe(Some(6)), Probe::Read);
        assert_eq!(guard.probe(None), Probe::Read);
    }

    #[test]
    fn a_probe_checks_the_armed_expectation_before_the_handled_sequence() {
        let mut guard = EchoGuard::new();

        assert_eq!(guard.probe(Some(7)), Probe::Read);
        guard.arm(Some(7), &written(&[(TEXT, b"alpha")]));

        assert_eq!(guard.probe(Some(7)), Probe::Echo);
    }

    #[test]
    fn a_handled_probe_echo_makes_later_probes_skip() {
        let mut guard = EchoGuard::new();
        guard.arm(Some(7), &written(&[(TEXT, b"alpha")]));

        assert_eq!(guard.probe(Some(7)), Probe::Echo);
        guard.record_handled(Some(7));
        guard.disarm();

        assert_eq!(guard.probe(Some(7)), Probe::Handled);
    }

    #[test]
    fn a_stale_handled_sequence_does_not_consume_the_armed_expectation() {
        let mut guard = EchoGuard::new();
        let observation = content(&[(TEXT, Some(b"alpha"))]);
        assert_eq!(guard.observe(Some(5), Some(&observation)), Verdict::Accept);
        guard.arm(Some(7), &written(&[(TEXT, b"alpha")]));

        assert_eq!(guard.probe(Some(5)), Probe::Handled);
        assert_eq!(guard.probe(Some(7)), Probe::Echo);
        assert_eq!(guard.observe(Some(7), Some(&observation)), Verdict::Echo);
    }

    #[test]
    fn an_observation_with_a_known_sequence_records_the_handled_sequence() {
        let mut guard = EchoGuard::new();
        let observation = content(&[(TEXT, Some(b"alpha"))]);

        assert_eq!(guard.observe(Some(4), Some(&observation)), Verdict::Accept);
        assert_eq!(guard.probe(Some(4)), Probe::Handled);
    }

    #[test]
    fn an_ignored_observation_with_a_known_sequence_records_the_handled_sequence() {
        let mut guard = EchoGuard::new();

        assert_eq!(guard.observe(Some(5), None), Verdict::Ignored);
        assert_eq!(guard.probe(Some(5)), Probe::Handled);
    }

    #[test]
    fn a_missing_sequence_records_nothing_as_handled() {
        let mut guard = EchoGuard::new();
        let observation = content(&[(TEXT, Some(b"alpha"))]);

        assert_eq!(guard.observe(None, Some(&observation)), Verdict::Accept);
        assert_eq!(guard.probe(None), Probe::Read);
        assert_eq!(guard.probe(Some(9)), Probe::Read);
    }
}
