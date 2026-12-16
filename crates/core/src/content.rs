//! Captured clipboard content: the model a platform adapter hands the core.
//!
//! Everything here is derived once, at capture time, and then treated as
//! immutable, so a later query or selection never reinterprets the bytes.

use std::collections::hash_map::DefaultHasher;
use std::fmt;
use std::hash::Hasher;
use std::sync::Arc;

/// The fixed 128 MiB ceiling on bytes read from one clipboard payload
/// Representation.
///
/// A Representation reporting more than this is never read, whatever the Size
/// budget says.
pub const READ_CEILING: u64 = 128 * 1024 * 1024;

/// The classification a platform adapter assigns to a Representation: content,
/// sensitivity marker, context, or denied handle.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum FormatRole {
    Content,
    Marker,
    Context,
    Denied,
}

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
    role: FormatRole,
    process_local_reference: bool,
}

impl Representation {
    pub fn with_role(
        format_id: u32,
        label: impl Into<String>,
        size: Option<u64>,
        bytes: Option<Arc<[u8]>>,
        role: FormatRole,
    ) -> Self {
        let bytes = bytes.filter(|bytes| !bytes.is_empty());
        Self {
            format_id,
            label: label.into(),
            size,
            bytes,
            role,
            process_local_reference: false,
        }
    }

    pub fn with_process_local_reference(mut self) -> Self {
        self.process_local_reference = true;
        self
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

    pub const fn role(&self) -> FormatRole {
        self.role
    }

    pub const fn is_process_local_reference(&self) -> bool {
        self.process_local_reference
    }

    pub fn is_retained(&self) -> bool {
        self.bytes().is_some()
    }

    /// Bytes this format is charged for: its label plus any retained block. A
    /// dropped block is not charged, though its label still is.
    pub(crate) fn stored_bytes(&self) -> usize {
        self.label.len() + self.bytes.as_ref().map_or(0, |bytes| bytes.len())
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

/// Component tags keep a read block, an unread block and a Display text from
/// ever folding to the same bytes.
const READ_BLOCK_TAG: u8 = 0;
const UNREAD_BLOCK_TAG: u8 = 1;
const DISPLAY_TEXT_TAG: u8 = 2;

/// An opaque identity for the content of one copy.
///
/// Two fingerprints compare equal when they fold the same components in
/// canonical order: ascending format id, with components sharing an id keeping
/// their recorded order. A process-local reference is declared explicitly by
/// the capture, never classified by label or format id: it is ignored unless it
/// is the copy's only component, so a reference does not distinguish two
/// captures of the same content while a reference-only copy keeps an identity
/// of its own. The digest stays private, so callers compare identities but
/// never inspect or recombine them. It is an in-memory identity: Rappel never
/// deserializes it or compares it across runs, so it may change with the Rust
/// version. Being a 64-bit digest, it cannot prove equality: a collision can in
/// principle make two different copies look the same.
#[derive(Clone, Copy, Eq, PartialEq)]
pub struct ContentFingerprint(u64);

impl fmt::Debug for ContentFingerprint {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("ContentFingerprint(..)")
    }
}

impl ContentFingerprint {
    /// Folds one Display text, the identity a text-only capture carries.
    pub fn of_display_text(text: &str) -> Self {
        let mut hasher = DefaultHasher::new();
        fold(&mut hasher, DISPLAY_TEXT_TAG, &[text.as_bytes()]);
        Self(hasher.finish())
    }

    /// Starts a fingerprint folding the blocks of one copy in any order.
    pub fn builder() -> FingerprintBuilder {
        FingerprintBuilder {
            components: Vec::new(),
        }
    }
}

/// Writes a kind tag, the whole payload's length and the payload itself into
/// one hasher, so a component's bytes can never be read as its neighbour's.
fn fold(hasher: &mut DefaultHasher, tag: u8, parts: &[&[u8]]) {
    let payload_len: usize = parts.iter().map(|part| part.len()).sum();
    hasher.write(&[tag]);
    hasher.write(&(payload_len as u64).to_le_bytes());
    for part in parts {
        hasher.write(part);
    }
}

/// Whether a folded component is ordinary content or a process-local
/// reference.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum ComponentReference {
    Ordinary,
    ProcessLocal,
}

impl ComponentReference {
    fn is_process_local(self) -> bool {
        self == Self::ProcessLocal
    }
}

/// One folded component: its format id, whether it is a process-local
/// reference, and the 64-bit value of its own fold.
struct FoldedComponent {
    format_id: u32,
    reference: ComponentReference,
    fold: u64,
}

/// Builds a [`ContentFingerprint`] by folding one component per call.
///
/// Components may arrive in any order: each call folds its own component as it
/// is recorded, so no payload is held, and `finish` combines those 64-bit
/// values in ascending format id. Two copies compare equal exactly when a
/// stable sort by format id would leave the same sequence of components, and it
/// costs one fold per component rather than any payload bytes.
///
/// Whether a component is a process-local reference is declared explicitly by
/// the call: `block` and `unread` record ordinary components, while
/// `block_reference` and `unread_reference` record references. The label and
/// format id never classify a component and the label is not folded, so
/// identity follows the format id and the block itself.
pub struct FingerprintBuilder {
    components: Vec<FoldedComponent>,
}

impl FingerprintBuilder {
    /// Folds one ordinary block the capture read, identified by its native
    /// format id.
    pub fn block(&mut self, format_id: u32, bytes: &[u8]) -> &mut Self {
        let format_id_bytes = format_id.to_le_bytes();
        self.fold_component(
            format_id,
            ComponentReference::Ordinary,
            READ_BLOCK_TAG,
            &[&format_id_bytes, bytes],
        );
        self
    }

    /// Folds one process-local reference block the capture read, identified by
    /// its native format id.
    pub fn block_reference(&mut self, format_id: u32, bytes: &[u8]) -> &mut Self {
        let format_id_bytes = format_id.to_le_bytes();
        self.fold_component(
            format_id,
            ComponentReference::ProcessLocal,
            READ_BLOCK_TAG,
            &[&format_id_bytes, bytes],
        );
        self
    }

    /// Folds one ordinary block the capture did not read, represented by its
    /// native format id and the size it reported, when known.
    pub fn unread(&mut self, format_id: u32, size: Option<u64>) -> &mut Self {
        self.fold_unread(format_id, ComponentReference::Ordinary, size);
        self
    }

    /// Folds one process-local reference block the capture did not read,
    /// represented by its native format id and the size it reported, when
    /// known.
    pub fn unread_reference(&mut self, format_id: u32, size: Option<u64>) -> &mut Self {
        self.fold_unread(format_id, ComponentReference::ProcessLocal, size);
        self
    }

    fn fold_unread(&mut self, format_id: u32, reference: ComponentReference, size: Option<u64>) {
        let format_id_bytes = format_id.to_le_bytes();
        let present = [u8::from(size.is_some())];
        match size {
            Some(size) => {
                let size_bytes = size.to_le_bytes();
                self.fold_component(
                    format_id,
                    reference,
                    UNREAD_BLOCK_TAG,
                    &[&format_id_bytes, &present, &size_bytes],
                );
            }
            None => {
                self.fold_component(
                    format_id,
                    reference,
                    UNREAD_BLOCK_TAG,
                    &[&format_id_bytes, &present],
                );
            }
        }
    }

    /// The identity folded from every component added so far.
    pub fn finish(self) -> ContentFingerprint {
        let mut components = self.components;
        // A process-local reference never identifies content, but when it is the
        // copy's only component it is all the identity there is.
        let sole_reference = components.len() == 1 && components[0].reference.is_process_local();
        if !sole_reference {
            components.retain(|component| !component.reference.is_process_local());
        }
        // Stable, so components sharing a format id keep their recorded order.
        components.sort_by_key(|component| component.format_id);
        let mut hasher = DefaultHasher::new();
        for component in components {
            hasher.write(&component.fold.to_le_bytes());
        }
        ContentFingerprint(hasher.finish())
    }

    /// Folds one component on its own and keeps the value under its format id,
    /// so a later component cannot change it and no bytes are retained.
    fn fold_component(
        &mut self,
        format_id: u32,
        reference: ComponentReference,
        tag: u8,
        parts: &[&[u8]],
    ) {
        let mut hasher = DefaultHasher::new();
        fold(&mut hasher, tag, parts);
        self.components.push(FoldedComponent {
            format_id,
            reference,
            fold: hasher.finish(),
        });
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
/// it, the optional file count and the fingerprint of the content it came from.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CapturedContent {
    display_text: String,
    kind: Kind,
    bundle: Bundle,
    file_count: Option<usize>,
    fingerprint: ContentFingerprint,
}

impl CapturedContent {
    pub fn new(
        display_text: impl Into<String>,
        kind: Kind,
        bundle: Bundle,
        file_count: Option<usize>,
        fingerprint: ContentFingerprint,
    ) -> Self {
        Self {
            display_text: display_text.into(),
            kind,
            bundle,
            file_count,
            fingerprint,
        }
    }

    /// The content of a plain-text capture: the text is its Display text, its
    /// Kind is Text, the Bundle is empty and there is no File count.
    pub fn text(text: impl Into<String>) -> Self {
        let display_text = text.into();
        let fingerprint = ContentFingerprint::of_display_text(&display_text);
        Self::new(
            display_text,
            Kind::Text,
            Bundle::default(),
            None,
            fingerprint,
        )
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

    pub const fn fingerprint(&self) -> ContentFingerprint {
        self.fingerprint
    }

    pub fn format_count(&self) -> usize {
        self.bundle.len()
    }

    /// Whether this content can be written back to the clipboard.
    ///
    /// A Kind Text capture always can, because its Display text is the copied
    /// text. Otherwise at least one Representation must carry bytes and have
    /// the Content role; marker, context and denied formats paste nothing on
    /// their own.
    pub fn is_restorable(&self) -> bool {
        if self.kind == Kind::Text {
            return true;
        }
        self.bundle.iter().any(|representation| {
            representation.is_retained() && representation.role() == FormatRole::Content
        })
    }
}
