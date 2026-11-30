//! History and its entries: the in-memory, newest-first collection of captures.

use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use crate::settings::{Settings, SizeBudget};

const SECONDS_PER_DAY: u64 = 24 * 60 * 60;

/// A caller-supplied time that orders entries and determines their age.
///
/// The core never reads the system clock, so callers choose the value and
/// tests stay deterministic.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd)]
pub struct RecencyTime(Duration);

impl RecencyTime {
    pub const fn new(elapsed: Duration) -> Self {
        Self(elapsed)
    }

    pub const fn get(self) -> Duration {
        self.0
    }
}

/// Core policy bounding history by entry count, text bytes and rolling age.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct HistoryLimits {
    pub max_entries: usize,
    pub size_budget: SizeBudget,
    pub age_window: Duration,
}

impl From<&Settings> for HistoryLimits {
    fn from(settings: &Settings) -> Self {
        Self {
            max_entries: settings.max_entries as usize,
            size_budget: settings.size_budget,
            age_window: Duration::from_secs(u64::from(settings.age_window_days) * SECONDS_PER_DAY),
        }
    }
}

/// One stored plain-text value together with the time that determines its position and age.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Entry {
    text: String,
    recency: RecencyTime,
}

impl Entry {
    pub fn new(text: impl Into<String>, recency: RecencyTime) -> Self {
        Self {
            text: text.into(),
            recency,
        }
    }

    pub fn text(&self) -> &str {
        &self.text
    }

    pub const fn recency(&self) -> RecencyTime {
        self.recency
    }

    /// UTF-8 bytes held by this entry's text; the unit of the size budget.
    pub fn byte_len(&self) -> usize {
        self.text.len()
    }
}

/// An opaque identity the core assigns to each Entry when it is captured.
///
/// It survives promotion and is never reused, even across History values,
/// so it can follow an Entry while its position changes and always names the
/// same text.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct EntryId(u64);

impl EntryId {
    fn next() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        Self(NEXT.fetch_add(1, Ordering::Relaxed))
    }
}

/// A plain-text value observed on the clipboard at a caller-supplied time.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Capture {
    pub text: String,
    pub recency: RecencyTime,
}

impl Capture {
    pub fn new(text: impl Into<String>, recency: RecencyTime) -> Self {
        Self {
            text: text.into(),
            recency,
        }
    }
}

/// The user's choice of an entry, expressed as its position and time.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Selection {
    pub index: usize,
    pub recency: RecencyTime,
}

impl Selection {
    pub const fn new(index: usize, recency: RecencyTime) -> Self {
        Self { index, recency }
    }
}

/// The effect of a Selection: the promoted entry's text and refreshed recency.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Promotion {
    pub text: String,
    pub recency: RecencyTime,
}

/// Whether a text is byte-for-byte identical to the newest entry's text.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Duplicate {
    No,
    Yes,
}

/// An entry position outside the history.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct SelectionError;

/// Whether an entry's age has reached the window at the supplied time.
fn is_expired(recency: RecencyTime, now: RecencyTime, window: Duration) -> bool {
    now.get().saturating_sub(recency.get()) >= window
}

/// Whether two texts compare equal after folding `\r\n` to `\n` on both sides.
fn line_ending_equivalent(left: &str, right: &str) -> bool {
    left.replace("\r\n", "\n") == right.replace("\r\n", "\n")
}

/// The ordered set of entries available to the user, newest first.
#[derive(Clone, Debug)]
pub struct History {
    entries: Vec<Entry>,
    /// The identity of each Entry, at the same position as in `entries`.
    ids: Vec<EntryId>,
    limits: HistoryLimits,
}

/// Two histories are equal when they hold the same entries under the same
/// limits; the identities the core assigned to those entries do not count.
impl PartialEq for History {
    fn eq(&self, other: &Self) -> bool {
        self.entries == other.entries && self.limits == other.limits
    }
}

impl Eq for History {}

impl Default for History {
    fn default() -> Self {
        Self::new()
    }
}

impl History {
    pub fn new() -> Self {
        Self::with_limits(HistoryLimits::from(&Settings::default()))
    }

    pub fn with_limits(limits: HistoryLimits) -> Self {
        Self {
            entries: Vec::new(),
            ids: Vec::new(),
            limits,
        }
    }

    /// Adds a non-empty capture as the newest entry unless it repeats the newest
    /// or is dropped as line-ending-equivalent to it.
    pub fn capture(&mut self, capture: Capture) {
        if capture.text.is_empty()
            || self.duplicate_of_head(&capture.text) == Duplicate::Yes
            || self
                .entries
                .first()
                .is_some_and(|head| line_ending_equivalent(head.text(), &capture.text))
        {
            return;
        }
        self.entries
            .insert(0, Entry::new(capture.text, capture.recency));
        self.ids.insert(0, EntryId::next());
        self.enforce(capture.recency);
    }

    /// Replaces the limits applied on the next capture or window open.
    pub fn set_limits(&mut self, limits: HistoryLimits) {
        self.limits = limits;
    }

    pub(crate) const fn limits(&self) -> HistoryLimits {
        self.limits
    }

    /// Enforces the current limits when the window opens at a caller-supplied time.
    pub fn open_window(&mut self, now: RecencyTime) {
        self.enforce(now);
    }

    /// Removes oldest entries until count, text bytes and age fit.
    fn enforce(&mut self, now: RecencyTime) {
        let mut bytes: usize = self.entries.iter().map(Entry::byte_len).sum();
        while let Some(index) = self.eviction_index(now, bytes) {
            bytes -= self.entries[index].byte_len();
            self.entries.remove(index);
            self.ids.remove(index);
        }
    }

    /// The oldest entry breaking any limit; expiry also applies to the only entry.
    fn eviction_index(&self, now: RecencyTime, bytes: usize) -> Option<usize> {
        let expired = self
            .entries
            .iter()
            .rposition(|entry| is_expired(entry.recency(), now, self.limits.age_window));
        if expired.is_some() {
            return expired;
        }

        let over_count = self.entries.len() > self.limits.max_entries;
        let over_bytes = bytes > self.limits.size_budget.bytes() as usize;
        if self.entries.len() > 1 && (over_count || over_bytes) {
            return Some(self.entries.len() - 1);
        }
        None
    }

    /// Moves the selected entry to the newest position and refreshes its recency.
    pub fn select(&mut self, selection: Selection) -> Result<Promotion, SelectionError> {
        if selection.index >= self.entries.len() {
            return Err(SelectionError);
        }

        let mut entry = self.entries.remove(selection.index);
        entry.recency = selection.recency;
        let promoted = Promotion {
            text: entry.text.clone(),
            recency: entry.recency,
        };
        self.entries.insert(0, entry);
        let id = self.ids.remove(selection.index);
        self.ids.insert(0, id);
        Ok(promoted)
    }

    /// Entries in recency order, newest first.
    pub fn entries(&self) -> &[Entry] {
        &self.entries
    }

    /// The identity of each Entry, in the same order as `entries`.
    pub(crate) fn ids(&self) -> &[EntryId] {
        &self.ids
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn duplicate_of_head(&self, text: &str) -> Duplicate {
        match self.entries.first() {
            Some(head) if head.text() == text => Duplicate::Yes,
            _ => Duplicate::No,
        }
    }
}
