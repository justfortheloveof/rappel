//! History and its entries: the in-memory, newest-first collection of captures.

use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use crate::content::{Bundle, CapturedContent, ContentFingerprint, Kind, Representation};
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
pub(crate) struct HistoryLimits {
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

/// One stored Captured content together with the time that determines its
/// position and age.
#[derive(Clone, Debug)]
pub struct Entry {
    id: EntryId,
    content: CapturedContent,
    recency: RecencyTime,
    char_count: usize,
    line_count: usize,
}

/// Two entries compare equal when they hold the same content, recency and
/// cached counts; the identity assigned at capture does not count.
impl PartialEq for Entry {
    fn eq(&self, other: &Self) -> bool {
        self.content == other.content
            && self.recency == other.recency
            && self.char_count == other.char_count
            && self.line_count == other.line_count
    }
}

impl Eq for Entry {}

impl Entry {
    pub fn new(text: impl Into<String>, recency: RecencyTime) -> Self {
        Self::from_content(CapturedContent::text(text), recency)
    }

    pub(crate) fn from_content(content: CapturedContent, recency: RecencyTime) -> Self {
        Self::from_content_with_id(content, recency, EntryId::next())
    }

    pub(crate) fn from_content_with_id(
        content: CapturedContent,
        recency: RecencyTime,
        id: EntryId,
    ) -> Self {
        let display_text = content.display_text();
        Self {
            id,
            char_count: char_count_of(display_text),
            line_count: line_count_of(display_text),
            content,
            recency,
        }
    }

    /// The identity the core assigned to this Entry when it was captured.
    pub const fn id(&self) -> EntryId {
        self.id
    }

    pub fn display_text(&self) -> &str {
        self.content.display_text()
    }

    pub const fn kind(&self) -> Kind {
        self.content.kind()
    }

    pub const fn bundle(&self) -> &Bundle {
        self.content.bundle()
    }

    pub(crate) const fn content(&self) -> &CapturedContent {
        &self.content
    }

    pub const fn file_count(&self) -> Option<usize> {
        self.content.file_count()
    }

    pub const fn fingerprint(&self) -> ContentFingerprint {
        self.content.fingerprint()
    }

    pub fn format_count(&self) -> usize {
        self.content.format_count()
    }

    /// Whether this entry can be written back to the clipboard. A View-only
    /// entry cannot.
    pub fn is_restorable(&self) -> bool {
        self.content.is_restorable()
    }

    pub const fn recency(&self) -> RecencyTime {
        self.recency
    }

    /// Bytes this entry is charged for eviction and the Size budget: its
    /// Display text, the label of every recorded Representation, retained or
    /// not, and every retained block, including a retained marker block.
    /// Native format ids and struct overhead are excluded. Unlike a View-only
    /// entry's [`Self::held_size`], eviction always charges retained blocks.
    pub fn byte_len(&self) -> usize {
        let bundle_bytes = self
            .content
            .bundle()
            .iter()
            .map(Representation::stored_bytes)
            .sum::<usize>();
        self.display_text_bytes() + bundle_bytes
    }

    /// The Held size this entry's Metadata line reports: a Restorable entry
    /// holds the same bytes as [`Self::byte_len`], while a View-only entry
    /// holds its Display text and every recorded Format label only,
    /// deliberately excluding any retained block, including a retained marker
    /// block that eviction still charges.
    pub fn held_size(&self) -> usize {
        if self.is_restorable() {
            return self.byte_len();
        }
        self.display_text_bytes() + self.label_bytes()
    }

    /// Codepoints in this entry's Display text once `\r\n` is normalised to
    /// `\n`, so a Windows line break counts as one character.
    pub const fn char_count(&self) -> usize {
        self.char_count
    }

    /// Lines in this entry's Display text once `\r\n` is normalised to `\n`:
    /// one plus its `\n` breaks, so a trailing break adds an empty line.
    pub const fn line_count(&self) -> usize {
        self.line_count
    }

    fn display_text_bytes(&self) -> usize {
        self.content.display_text().len()
    }

    fn label_bytes(&self) -> usize {
        self.content
            .bundle()
            .iter()
            .map(|representation| representation.label().len())
            .sum()
    }
}

/// Both the subtraction and the normalisation it stands in for match `\r\n`
/// non-overlapping from the left, so a fold costs exactly one codepoint each.
fn char_count_of(text: &str) -> usize {
    text.chars().count() - text.matches("\r\n").count()
}

/// Normalising `\r\n` to `\n` leaves the number of `\n` breaks unchanged.
fn line_count_of(text: &str) -> usize {
    text.matches('\n').count() + 1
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

/// Captured content observed on the clipboard at a caller-supplied time.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Capture {
    content: CapturedContent,
    recency: RecencyTime,
}

impl Capture {
    pub fn new(text: impl Into<String>, recency: RecencyTime) -> Self {
        Self::from_content(CapturedContent::text(text), recency)
    }

    pub fn from_content(content: CapturedContent, recency: RecencyTime) -> Self {
        Self { content, recency }
    }

    pub const fn content(&self) -> &CapturedContent {
        &self.content
    }

    pub fn into_content(self) -> CapturedContent {
        self.content
    }

    pub const fn recency(&self) -> RecencyTime {
        self.recency
    }
}

/// The effect of a Selection: the promoted entry's content and refreshed recency.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Promotion {
    content: CapturedContent,
    recency: RecencyTime,
}

impl Promotion {
    pub const fn content(&self) -> &CapturedContent {
        &self.content
    }

    pub fn into_content(self) -> CapturedContent {
        self.content
    }

    pub const fn recency(&self) -> RecencyTime {
        self.recency
    }
}

/// Whether an entry's age has reached the window at the supplied time.
fn is_expired(recency: RecencyTime, now: RecencyTime, window: Duration) -> bool {
    now.get().saturating_sub(recency.get()) >= window
}

/// Whether two texts compare equal after folding `\r\n` to `\n` on both sides.
///
/// The comparison is made character by character, so checking a Capture
/// against the newest Entry never allocates a copy of either text.
fn line_ending_equivalent(left: &str, right: &str) -> bool {
    NormalisedLineEndings {
        chars: left.chars(),
    }
    .eq(NormalisedLineEndings {
        chars: right.chars(),
    })
}

/// A text's characters with each `\r\n` yielded as a single `\n`.
struct NormalisedLineEndings<'a> {
    chars: std::str::Chars<'a>,
}

impl Iterator for NormalisedLineEndings<'_> {
    type Item = char;

    fn next(&mut self) -> Option<char> {
        match self.chars.next()? {
            '\r' if self.chars.as_str().starts_with('\n') => {
                self.chars.next();
                Some('\n')
            }
            other => Some(other),
        }
    }
}

/// The ordered set of entries available to the user, newest first.
#[derive(Clone, Debug)]
pub(crate) struct History {
    entries: Vec<Entry>,
    limits: HistoryLimits,
}

impl History {
    pub fn with_limits(limits: HistoryLimits) -> Self {
        Self {
            entries: Vec::new(),
            limits,
        }
    }

    /// Adds a non-empty capture as the newest entry unless it repeats the newest
    /// entry's content, reporting whether it was stored.
    pub fn capture(&mut self, capture: Capture) -> bool {
        let recency = capture.recency;
        let content = capture.content;
        if content.display_text().is_empty() || self.is_duplicate_of_head(&content) {
            return false;
        }
        self.entries
            .insert(0, Entry::from_content(content, recency));
        self.enforce(recency);
        true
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

    /// Promotes the Entry with `id` to newest with `recency`, keeping its
    /// identity and Captured content. When that Entry is no longer in History,
    /// reinserts its Captured content as newest with `recency` under the same
    /// identity and enforces the current limits.
    pub(crate) fn promote_or_reinsert(
        &mut self,
        id: EntryId,
        content: CapturedContent,
        recency: RecencyTime,
    ) -> Promotion {
        let existing = self.entries.iter().position(|entry| entry.id() == id);
        let entry = match existing {
            Some(index) => {
                let mut entry = self.entries.remove(index);
                entry.recency = recency;
                entry
            }
            None => Entry::from_content_with_id(content, recency, id),
        };
        let promotion = Promotion {
            content: entry.content.clone(),
            recency: entry.recency,
        };
        self.entries.insert(0, entry);
        if existing.is_none() {
            self.enforce(recency);
        }
        promotion
    }

    /// Entries in recency order, newest first.
    pub fn entries(&self) -> &[Entry] {
        &self.entries
    }

    /// Whether History holds no Entries.
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Whether `content` repeats the newest entry.
    ///
    /// Two Kind Text contents compare by Display text with `\r\n` folded to
    /// `\n`, so the text rule overrides their fingerprints. Every other pair
    /// collapses only when the fingerprints match.
    fn is_duplicate_of_head(&self, content: &CapturedContent) -> bool {
        let Some(head) = self.entries.first() else {
            return false;
        };
        if head.kind() == Kind::Text && content.kind() == Kind::Text {
            return line_ending_equivalent(head.display_text(), content.display_text());
        }
        head.fingerprint() == content.fingerprint()
    }
}
