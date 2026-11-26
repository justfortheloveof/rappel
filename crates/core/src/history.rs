//! History and its entries: the in-memory, newest-first collection of captures.

use std::time::Duration;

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

/// The ordered set of entries available to the user, newest first.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct History {
    entries: Vec<Entry>,
}

impl History {
    pub fn new() -> Self {
        Self {
            entries: Vec::new(),
        }
    }

    /// Adds a non-empty capture as the newest entry unless it repeats the newest.
    pub fn capture(&mut self, capture: Capture) {
        if capture.text.is_empty() || self.duplicate_of_head(&capture.text) == Duplicate::Yes {
            return;
        }
        self.entries
            .insert(0, Entry::new(capture.text, capture.recency));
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
        Ok(promoted)
    }

    /// Entries in recency order, newest first.
    pub fn entries(&self) -> &[Entry] {
        &self.entries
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
