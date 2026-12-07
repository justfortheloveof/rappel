//! Pure pending-set echo suppression.
//!
//! The Wayland watcher supplies text and an injected clock; this module only
//! decides whether a clipboard change is our own write or a capture for core
//! policy. No Wayland types cross this boundary.

use std::collections::VecDeque;
use std::time::{Duration, Instant};

const CAPACITY: usize = 16;
/// Bounds the poison window of a lingering expectation; echoes are millisecond-fast.
const LIFETIME: Duration = Duration::from_secs(30);

/// What the watcher does with one clipboard change.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) enum Observation {
    /// The change is the echo of a write we just served.
    Echo,
    /// Text to hand to core capture policy.
    Capture(String),
    /// No usable text; no expectation is consumed.
    Ignored,
}

#[derive(Clone, Debug)]
struct PendingEcho {
    text: String,
    written_at: Instant,
}

#[derive(Debug)]
pub(crate) struct EchoGuard {
    pending: VecDeque<PendingEcho>,
}

impl EchoGuard {
    pub(crate) fn new() -> Self {
        Self {
            pending: VecDeque::new(),
        }
    }

    /// Arms an expectation before the write is attempted, so a fast echo cannot
    /// beat the arm. The oldest expectation is dropped at the cap.
    pub(crate) fn write(&mut self, text: &str, now: Instant) {
        self.expire(now);
        if self.pending.len() == CAPACITY {
            self.pending.pop_front();
        }
        self.pending.push_back(PendingEcho {
            text: text.to_owned(),
            written_at: now,
        });
    }

    /// Removes one expectation of a write that did not reach the clipboard.
    pub(crate) fn write_failed(&mut self, text: &str) {
        if let Some(index) = self.pending.iter().rposition(|entry| entry.text == text) {
            self.pending.remove(index);
        }
    }

    /// Classifies one clipboard observation against the pending expectations.
    /// An ignored observation (no text, or empty text) consumes nothing.
    pub(crate) fn observe(&mut self, text: Option<String>, now: Instant) -> Observation {
        let Some(text) = text.filter(|text| !text.is_empty()) else {
            return Observation::Ignored;
        };

        self.expire(now);
        match self.pending.iter().position(|entry| entry.text == text) {
            Some(index) => {
                self.pending.remove(index);
                Observation::Echo
            }
            None => Observation::Capture(text),
        }
    }

    fn expire(&mut self, now: Instant) {
        self.pending
            .retain(|entry| now.saturating_duration_since(entry.written_at) < LIFETIME);
    }
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use super::{EchoGuard, Observation};

    #[test]
    fn an_exact_match_is_an_echo_and_consumes_one_expectation() {
        let now = Instant::now();
        let mut guard = EchoGuard::new();
        guard.write("alpha", now);

        assert_eq!(guard.observe(Some("alpha".into()), now), Observation::Echo);
        assert_eq!(
            guard.observe(Some("alpha".into()), now),
            Observation::Capture("alpha".into())
        );
    }

    #[test]
    fn non_text_and_empty_observations_consume_nothing() {
        let now = Instant::now();
        let mut guard = EchoGuard::new();
        guard.write("alpha", now);

        assert_eq!(guard.observe(None, now), Observation::Ignored);
        assert_eq!(
            guard.observe(Some(String::new()), now),
            Observation::Ignored
        );
        assert_eq!(guard.observe(Some("alpha".into()), now), Observation::Echo);
    }

    #[test]
    fn a_capture_leaves_pending_expectations_untouched() {
        let now = Instant::now();
        let mut guard = EchoGuard::new();
        guard.write("alpha", now);

        assert_eq!(
            guard.observe(Some("beta".into()), now),
            Observation::Capture("beta".into())
        );
        assert_eq!(guard.observe(Some("alpha".into()), now), Observation::Echo);
    }

    #[test]
    fn the_cap_drops_the_oldest_expectation() {
        let now = Instant::now();
        let mut guard = EchoGuard::new();
        for index in 0..16 {
            guard.write(&format!("text-{index}"), now);
        }
        guard.write("newest", now);

        assert_eq!(
            guard.observe(Some("text-0".into()), now),
            Observation::Capture("text-0".into())
        );
        assert_eq!(guard.observe(Some("newest".into()), now), Observation::Echo);
    }

    #[test]
    fn expectations_expire_at_thirty_seconds() {
        let now = Instant::now();
        let mut guard = EchoGuard::new();
        guard.write("alpha", now);
        guard.write("beta", now);

        assert_eq!(
            guard.observe(Some("alpha".into()), now + Duration::from_secs(29)),
            Observation::Echo
        );
        assert_eq!(
            guard.observe(Some("beta".into()), now + Duration::from_secs(30)),
            Observation::Capture("beta".into())
        );
    }

    #[test]
    fn a_failed_write_clears_one_matching_expectation() {
        let now = Instant::now();
        let mut guard = EchoGuard::new();
        guard.write("alpha", now);
        guard.write("alpha", now);
        guard.write("beta", now);

        guard.write_failed("alpha");

        assert_eq!(guard.observe(Some("beta".into()), now), Observation::Echo);
        assert_eq!(guard.observe(Some("alpha".into()), now), Observation::Echo);
        assert_eq!(
            guard.observe(Some("alpha".into()), now),
            Observation::Capture("alpha".into())
        );
    }
}
