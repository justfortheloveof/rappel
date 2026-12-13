//! Captured clipboard content: the model a platform adapter hands the core.
//!
//! Everything here is derived once, at capture time, and then treated as
//! immutable, so a later query or selection never reinterprets the bytes.

use std::sync::Arc;

/// One recorded clipboard format together with the bytes Rappel retains.
///
/// Bytes are immutable and shared, so selecting an Entry never copies them. A
/// retained block is never empty: no bytes held, a zero-length block and an
/// unread block all look the same from here.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Representation {
    format_id: u32,
    label: String,
    size: Option<u64>,
    bytes: Option<Arc<[u8]>>,
}

impl Representation {
    pub fn new(
        format_id: u32,
        label: impl Into<String>,
        size: Option<u64>,
        bytes: Option<Arc<[u8]>>,
    ) -> Self {
        let bytes = bytes.filter(|bytes| !bytes.is_empty());
        Self {
            format_id,
            label: label.into(),
            size,
            bytes,
        }
    }

    pub const fn format_id(&self) -> u32 {
        self.format_id
    }

    pub fn label(&self) -> &str {
        &self.label
    }

    pub const fn size(&self) -> Option<u64> {
        self.size
    }

    pub fn bytes(&self) -> Option<&Arc<[u8]>> {
        self.bytes.as_ref()
    }

    pub fn is_retained(&self) -> bool {
        self.bytes().is_some()
    }
}

/// The ordered Representations captured from one copy.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct Bundle(Vec<Representation>);

impl Bundle {
    pub fn new(representations: Vec<Representation>) -> Self {
        Self(representations)
    }

    pub fn len(&self) -> usize {
        self.0.len()
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub fn iter(&self) -> impl Iterator<Item = &Representation> {
        self.0.iter()
    }

    pub fn get(&self, index: usize) -> Option<&Representation> {
        self.0.get(index)
    }
}

impl From<Vec<Representation>> for Bundle {
    fn from(representations: Vec<Representation>) -> Self {
        Self(representations)
    }
}

/// The Display-text branch that produced a capture's string.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Kind {
    Text,
    RichText,
    Image,
    Files,
    Other,
}

/// One copy's Captured content: the Display text, its Kind, the Bundle behind
/// it and the optional file count.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CapturedContent {
    display_text: String,
    kind: Kind,
    bundle: Bundle,
    file_count: Option<usize>,
}

impl CapturedContent {
    pub fn new(
        display_text: impl Into<String>,
        kind: Kind,
        bundle: Bundle,
        file_count: Option<usize>,
    ) -> Self {
        Self {
            display_text: display_text.into(),
            kind,
            bundle,
            file_count,
        }
    }

    pub fn display_text(&self) -> &str {
        &self.display_text
    }

    pub const fn kind(&self) -> Kind {
        self.kind
    }

    pub const fn bundle(&self) -> &Bundle {
        &self.bundle
    }

    pub const fn file_count(&self) -> Option<usize> {
        self.file_count
    }

    pub fn format_count(&self) -> usize {
        self.bundle.len()
    }
}
