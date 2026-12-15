//! Platform-independent capture policy for the Windows shell.
//!
//! The OS layer enumerates clipboard formats and supplies their blocks; this
//! module decides what each one is and what it is called. It is unit-tested on
//! Linux and has no `windows` imports (no `windows-sys`, no `clipboard-win`).

use std::borrow::Cow;
use std::sync::Arc;

use rappel_core::{
    Bundle, CapturedContent, ContentFingerprint, FingerprintBuilder, FormatRole, Kind,
    Representation, SizeBudget,
};

/// The most Rappel ever reads from one Representation.
///
/// The retention caps and the adapter's read guard both derive from it.
pub(crate) const READ_CEILING: u64 = 128 * 1024 * 1024;

/// The most Representations one Entry records, however many the source offers.
pub(crate) const MAX_REPRESENTATIONS: usize = 256;

/// The most path or label text one Display text ever carries.
const DISPLAY_TEXT_CAP: usize = 64 * 1024;

/// The separator between labels.
const DISPLAY_SEPARATOR: &str = ", ";

/// The prefix that opens an Image Display text.
const IMAGE_DISPLAY_PREFIX: &str = "\u{f4e5} ";

/// The prefix that opens a single-path File list Display text.
const FILE_DISPLAY_PREFIX: &str = "\u{f4a5} File:\n";

/// The prefix that opens a multi-path Files list Display text.
const FILES_DISPLAY_PREFIX: &str = "\u{f4a5} Files:\n";

/// The line break between the paths of a file list.
const DISPLAY_LINE_BREAK: &str = "\n";

/// The fixed size of a `DROPFILES` header, in bytes.
const DROPFILES_HEADER_SIZE: usize = 20;

/// ANSI text, a byte string in the clipboard's code page.
pub(crate) const CF_TEXT: u32 = 1;
/// OEM text, a byte string in the OEM code page.
pub(crate) const CF_OEMTEXT: u32 = 7;
/// UTF-16 text, the format the shell prefers.
pub(crate) const CF_UNICODETEXT: u32 = 13;
/// A `DROPFILES` block carrying file paths.
pub(crate) const CF_HDROP: u32 = 15;
/// A device-independent bitmap.
pub(crate) const CF_DIB: u32 = 8;
/// A device-independent bitmap with the V5 header.
pub(crate) const CF_DIBV5: u32 = 17;
/// The locale of the copied text: context, never content.
pub(crate) const CF_LOCALE: u32 = 16;
/// A GDI bitmap handle.
pub(crate) const CF_BITMAP: u32 = 2;
/// A GDI palette handle.
pub(crate) const CF_PALETTE: u32 = 9;
/// An enhanced-metafile handle.
pub(crate) const CF_ENHMETAFILE: u32 = 14;
/// A `METAFILEPICT` block holding a live metafile handle.
pub(crate) const CF_METAFILEPICT: u32 = 3;
/// A format drawn by the clipboard owner.
pub(crate) const CF_OWNERDISPLAY: u32 = 0x0080;
/// The display fallback of `CF_TEXT`.
pub(crate) const CF_DSPTEXT: u32 = 0x0081;
/// The display fallback of `CF_BITMAP`.
pub(crate) const CF_DSPBITMAP: u32 = 0x0082;
/// The display fallback of `CF_METAFILEPICT`.
pub(crate) const CF_DSPMETAFILEPICT: u32 = 0x0083;
/// The display fallback of `CF_ENHMETAFILE`.
pub(crate) const CF_DSPENHMETAFILE: u32 = 0x008E;
/// First id of the private GDI-object range.
pub(crate) const CF_GDIOBJFIRST: u32 = 0x0300;
/// Last id of the private GDI-object range.
pub(crate) const CF_GDIOBJLAST: u32 = 0x03FF;

/// The plain-text formats, in the order the Display text prefers them.
const PLAIN_TEXT_FORMATS: [u32; 3] = [CF_UNICODETEXT, CF_TEXT, CF_OEMTEXT];

/// The registered name of the OLE clipboard reference: an eight-byte
/// process-local handle rather than content, matched ASCII-case-insensitively.
const DATA_OBJECT: &str = "DataObject";

/// The byte length reported for one enumerated format, when the platform can
/// distinguish the possibilities.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum SizeState {
    /// The platform could not report a length; the block is never read.
    Unknown,
    /// The platform reported a present but empty block; it is never read.
    Zero,
    /// The platform reported a byte length; it is read only when allowed.
    Known(u64),
}

impl SizeState {
    /// The byte length recorded in the Entry's inventory, when known.
    fn recorded_size(self) -> Option<u64> {
        match self {
            Self::Unknown => None,
            Self::Zero => Some(0),
            Self::Known(length) => Some(length),
        }
    }
}

/// One enumerated clipboard format: its native id, the registered name when the
/// platform has one, and its size state when the platform has probed one.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct Descriptor {
    pub(crate) id: u32,
    pub(crate) name: Option<String>,
    pub(crate) size: SizeState,
}

/// The image encoding a descriptor claims.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum ImageFormat {
    /// A device-independent bitmap, or a whole BMP file.
    Dib,
    /// A PNG stream.
    Png,
}

/// The clipboard as one observation sees it.
///
/// The trait is deliberately not object-safe: no caller needs a trait object,
/// and the port is only ever used generically.
pub(crate) trait ClipboardSource: Sized {
    /// The available formats, in enumeration order.
    fn descriptors(&mut self) -> Vec<Descriptor>;

    /// The bytes of one block, or `None` when the source will not or cannot
    /// supply it.
    ///
    /// The policy only calls this with a descriptor whose size is known,
    /// non-zero and at or below [`READ_CEILING`], so it needs no separate
    /// "present but empty" outcome.
    fn read(&mut self, descriptor: &Descriptor) -> Option<Arc<[u8]>>;

    /// The clipboard sequence number, sampled while the same observation is
    /// still open.
    ///
    /// It belongs to the port because it is part of one clipboard observation,
    /// not a separate global read.
    fn sequence(&mut self) -> Option<u32>;
}

/// A system code page used to decode legacy clipboard text.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum CodePage {
    /// The system ANSI code page.
    Ansi,
    /// The system OEM code page.
    Oem,
}

/// Decodes clipboard bytes in a selected system code page.
///
/// The capture policy is platform-neutral and never implements a code-page
/// conversion itself; the platform adapter supplies the implementation.
/// Callers pass byte slices already cut at the first NUL.
pub(crate) trait TextDecoder {
    /// Decodes clipboard bytes in the selected system code page into text.
    fn decode(&self, bytes: &[u8], code_page: CodePage) -> String;

    /// The UTF-8 byte length `decode` will produce for the same bytes,
    /// measured without building decoded text so an over-cap file path can be
    /// skipped before a string is allocated.
    fn decoded_len(&self, bytes: &[u8], code_page: CodePage) -> usize;
}

/// Whether a format carries a live handle that must never be read or restored
/// verbatim.
pub(crate) fn is_denied_handle(id: u32) -> bool {
    matches!(
        id,
        CF_BITMAP
            | CF_PALETTE
            | CF_ENHMETAFILE
            | CF_METAFILEPICT
            | CF_OWNERDISPLAY
            | CF_DSPTEXT
            | CF_DSPBITMAP
            | CF_DSPMETAFILEPICT
            | CF_DSPENHMETAFILE
    ) || (CF_GDIOBJFIRST..=CF_GDIOBJLAST).contains(&id)
}

impl Descriptor {
    /// Classifies the format.
    pub(crate) fn role(&self) -> FormatRole {
        if is_denied_handle(self.id) {
            return FormatRole::Denied;
        }
        if self.is_marker() {
            return FormatRole::Marker;
        }
        if self.id == CF_LOCALE {
            return FormatRole::Context;
        }
        FormatRole::Content
    }

    /// Whether the format names a process-local reference such as `DataObject`.
    pub(crate) fn is_process_local_reference(&self) -> bool {
        self.name
            .as_deref()
            .is_some_and(|name| name.eq_ignore_ascii_case(DATA_OBJECT))
    }

    /// Builds the recorded Representation, carrying this format's role and
    /// process-local-reference property.
    fn representation(
        &self,
        label: String,
        size: Option<u64>,
        bytes: Option<Arc<[u8]>>,
    ) -> Representation {
        let representation = Representation::with_role(self.id, label, size, bytes, self.role());
        if self.is_process_local_reference() {
            representation.with_process_local_reference()
        } else {
            representation
        }
    }

    /// The image encoding this descriptor claims, when it is an image.
    fn image_format(&self) -> Option<ImageFormat> {
        if matches!(self.id, CF_DIB | CF_DIBV5) {
            return Some(ImageFormat::Dib);
        }
        self.name.as_deref().and_then(|name| {
            (name.eq_ignore_ascii_case("PNG") || name.eq_ignore_ascii_case("image/png"))
                .then_some(ImageFormat::Png)
        })
    }

    /// Sensitivity markers are matched by name, in ASCII-only case.
    fn is_marker(&self) -> bool {
        const MARKERS: [&str; 3] = [
            "ExcludeClipboardContentFromMonitorProcessing",
            "Clipboard Viewer Ignore",
            "CanIncludeInClipboardHistory",
        ];
        self.name.as_deref().is_some_and(|name| {
            MARKERS
                .iter()
                .any(|marker| name.eq_ignore_ascii_case(marker))
        })
    }

    /// The format's display label.
    ///
    /// A recorded name is used verbatim. Predefined formats have no runtime
    /// name, so they fall back to a fixed table, and any other id is rendered
    /// as `Format 0xNNNN`.
    pub(crate) fn label(&self) -> String {
        if let Some(name) = &self.name {
            return name.clone();
        }
        if let Some(label) = Self::predefined_label(self.id) {
            return label.to_owned();
        }
        format!("Format 0x{:04X}", self.id)
    }

    /// The label of a predefined format, which has no runtime name.
    fn predefined_label(id: u32) -> Option<&'static str> {
        Some(match id {
            CF_TEXT => "CF_TEXT",
            CF_OEMTEXT => "CF_OEMTEXT",
            CF_UNICODETEXT => "CF_UNICODETEXT",
            CF_HDROP => "CF_HDROP",
            CF_DIB => "CF_DIB",
            CF_DIBV5 => "CF_DIBV5",
            CF_LOCALE => "CF_LOCALE",
            CF_BITMAP => "CF_BITMAP",
            CF_PALETTE => "CF_PALETTE",
            CF_ENHMETAFILE => "CF_ENHMETAFILE",
            CF_METAFILEPICT => "CF_METAFILEPICT",
            CF_OWNERDISPLAY => "CF_OWNERDISPLAY",
            CF_DSPTEXT => "CF_DSPTEXT",
            CF_DSPBITMAP => "CF_DSPBITMAP",
            CF_DSPMETAFILEPICT => "CF_DSPMETAFILEPICT",
            CF_DSPENHMETAFILE => "CF_DSPENHMETAFILE",
            _ => return None,
        })
    }

    /// The reported size when the policy may read this block.
    ///
    /// Only a known, non-zero size at or below the Read ceiling qualifies: the
    /// size gates the read, and a denied handle never does.
    pub(crate) fn readable_size(&self) -> Option<u64> {
        if self.role() == FormatRole::Denied {
            return None;
        }
        match self.size {
            SizeState::Known(size) if size != 0 && size <= READ_CEILING => Some(size),
            _ => None,
        }
    }

    /// The size recorded in the Entry's inventory.
    ///
    /// A denied handle carries no byte length, whatever the platform reported.
    fn recorded_size(&self) -> Option<u64> {
        match self.role() {
            FormatRole::Denied => None,
            _ => self.size.recorded_size(),
        }
    }
}

/// Reads a descriptor's block when the policy may read it.
///
/// Every read goes through this one gate, so a denied handle, an unknown size,
/// a zero-length block and one above the Read ceiling are never fetched.
fn read_block(
    descriptor: &Descriptor,
    read: &mut impl FnMut(&Descriptor) -> Option<Arc<[u8]>>,
) -> Option<Arc<[u8]>> {
    descriptor.readable_size().and_then(|_| read(descriptor))
}

/// Reads, fingerprints and retains the blocks of one copy.
struct Recorder<R> {
    read: R,
    cap: u64,
    retained_bytes: u64,
    fingerprint: FingerprintBuilder,
}

impl<R: FnMut(&Descriptor) -> Option<Arc<[u8]>>> Recorder<R> {
    /// Starts a recording whose per-Representation and per-Entry caps are both
    /// the smaller of the Read ceiling and the Size budget.
    fn new(read: R, size_budget: SizeBudget) -> Self {
        Self {
            read,
            cap: READ_CEILING.min(size_budget.bytes()),
            retained_bytes: 0,
            fingerprint: ContentFingerprint::builder(),
        }
    }

    /// Reads and hashes one descriptor's block when allowed, then records the
    /// Representation with the bytes that fit.
    ///
    /// When retention keeps no bytes for the block, `on_dropped` receives them
    /// while they are still available so any display fact can be derived before
    /// the block is released.
    fn record_with_dropped<F>(&mut self, descriptor: &Descriptor, on_dropped: F) -> Representation
    where
        F: FnOnce(&Descriptor, &[u8]),
    {
        let Some(block) = read_block(descriptor, &mut self.read) else {
            return self.record_unread(descriptor);
        };
        let label = descriptor.label();
        if descriptor.is_process_local_reference() {
            self.fingerprint.block_reference(descriptor.id, &block);
        } else {
            self.fingerprint.block(descriptor.id, &block);
        }
        let retained = self.retain(&block);
        if retained.is_none() {
            on_dropped(descriptor, &block);
        }
        descriptor.representation(label, descriptor.recorded_size(), retained)
    }

    /// The fingerprint folded from every block recorded so far.
    fn finish(self) -> ContentFingerprint {
        self.fingerprint.finish()
    }

    /// Folds a block the policy did not read and records it without bytes.
    fn record_unread(&mut self, descriptor: &Descriptor) -> Representation {
        let label = descriptor.label();
        let size = descriptor.recorded_size();
        if descriptor.is_process_local_reference() {
            self.fingerprint.unread_reference(descriptor.id, size);
        } else {
            self.fingerprint.unread(descriptor.id, size);
        }
        descriptor.representation(label, size, None)
    }

    /// Keeps a block only when it is non-empty and fits the caps, charging
    /// retained bytes only.
    fn retain(&mut self, block: &Arc<[u8]>) -> Option<Arc<[u8]>> {
        let length = block.len() as u64;
        if length == 0 || length > self.cap || self.retained_bytes.saturating_add(length) > self.cap
        {
            return None;
        }
        self.retained_bytes = self.retained_bytes.saturating_add(length);
        Some(Arc::clone(block))
    }
}

/// A pre-rendered file-list Display text and the total number of valid paths.
#[derive(Clone, Debug, Eq, PartialEq)]
struct FileListSummary {
    display_text: String,
    path_count: usize,
}

/// A display fact derived while reading a block that retention will not keep.
enum DroppedFact {
    /// A file list that held at least one path.
    FileList(FileListSummary),
    /// A readable image; `None` means its header did not parse.
    Image(Option<(u32, u32)>),
    /// The decoded text of a plain-text block that decoded non-empty.
    Text { format_id: u32, text: String },
}

/// Display facts derived while reading blocks that retention will not keep.
///
/// Retained blocks supply their display facts from the bundle when the branch
/// is chosen; only facts from dropped blocks are stored here. A fact that a
/// higher-precedence capture or text preference can no longer use is discarded
/// immediately.
struct DroppedFacts {
    facts: Vec<Option<DroppedFact>>,
    file_list_found: bool,
    readable_image_found: bool,
}

impl DroppedFacts {
    /// Allocates one fact slot per recorded descriptor.
    fn new(len: usize) -> Self {
        Self {
            facts: (0..len).map(|_| None).collect(),
            file_list_found: false,
            readable_image_found: false,
        }
    }

    /// Derives the display fact this dropped block can supply, if any.
    fn record(
        &mut self,
        index: usize,
        descriptor: &Descriptor,
        block: &[u8],
        decoder: &impl TextDecoder,
    ) {
        if self.file_list_found {
            return;
        }
        let Some(fact) = dropped_fact(descriptor, block, self.readable_image_found, decoder) else {
            return;
        };
        match fact {
            DroppedFact::FileList(_) => {
                for slot in &mut self.facts {
                    *slot = None;
                }
                self.file_list_found = true;
                self.facts[index] = Some(fact);
            }
            DroppedFact::Image(_) => {
                if !self.readable_image_found {
                    self.readable_image_found = true;
                    self.clear_text_facts();
                }
                self.facts[index] = Some(fact);
            }
            DroppedFact::Text { format_id, .. } => {
                self.record_text_fact(index, format_id, fact);
            }
        }
    }

    /// Keeps a dropped text fact only when no higher or equal preference is
    /// already held, dropping any lower-preference candidate it supersedes.
    fn record_text_fact(&mut self, index: usize, format_id: u32, fact: DroppedFact) {
        let Some(rank) = plain_text_rank(format_id) else {
            return;
        };
        let mut superseded = false;
        for slot in &self.facts {
            let Some(DroppedFact::Text {
                format_id: existing,
                ..
            }) = slot
            else {
                continue;
            };
            let Some(existing_rank) = plain_text_rank(*existing) else {
                continue;
            };
            if existing_rank <= rank {
                superseded = true;
                break;
            }
        }
        if superseded {
            return;
        }
        self.clear_text_facts();
        self.facts[index] = Some(fact);
    }

    /// Discards every stored text candidate.
    fn clear_text_facts(&mut self) {
        for slot in &mut self.facts {
            if matches!(slot, Some(DroppedFact::Text { .. })) {
                *slot = None;
            }
        }
    }

    /// Takes a dropped file list when one is stored for this index.
    fn take_file_list(&mut self, index: usize) -> Option<FileListSummary> {
        let taken = self.facts.get_mut(index)?.take()?;
        match taken {
            DroppedFact::FileList(file_list) => Some(file_list),
            other => {
                self.facts[index] = Some(other);
                None
            }
        }
    }

    /// Takes a dropped image's dimensions when one is stored for this index.
    fn take_image(&mut self, index: usize) -> Option<Option<(u32, u32)>> {
        if let Some(DroppedFact::Image(dimensions)) =
            self.facts.get_mut(index).and_then(Option::as_mut)
        {
            return Some(*dimensions);
        }
        None
    }

    /// Takes a dropped text block's decoded text when one is stored for this
    /// index.
    fn take_text(&mut self, index: usize) -> Option<String> {
        if let Some(DroppedFact::Text { text, .. }) =
            self.facts.get_mut(index).and_then(Option::as_mut)
        {
            return Some(std::mem::take(text));
        }
        None
    }
}

/// The display fact a dropped content block can still supply, if any.
fn dropped_fact(
    descriptor: &Descriptor,
    block: &[u8],
    skip_text: bool,
    decoder: &impl TextDecoder,
) -> Option<DroppedFact> {
    if descriptor.role() != FormatRole::Content {
        return None;
    }
    if descriptor.id == CF_HDROP
        && let Some(paths) = parse_dropfiles(block, decoder)
    {
        return Some(DroppedFact::FileList(paths));
    }
    if let Some(format) = descriptor.image_format() {
        return Some(DroppedFact::Image(parse_image_dimensions(format, block)));
    }
    if !skip_text && is_plain_text_format(descriptor.id) {
        let format_id = descriptor.id;
        return decode_plain_text(format_id, block, decoder)
            .map(|text| DroppedFact::Text { format_id, text });
    }
    None
}

/// The Display text, the branch that produced it, and the parsed file count.
///
/// Only the capture assembly consumes this, so it never leaves the module.
#[derive(Clone, Debug, Eq, PartialEq)]
struct DerivedDisplayText {
    display_text: String,
    kind: rappel_core::Kind,
    file_count: Option<usize>,
}

/// Derives the Display text from the recorded descriptors and their blocks.
///
/// Retained blocks are read from the bundle only after the branch is chosen, so
/// a file-list branch never decodes retained text formats.
fn derive_display_text(
    descriptors: &[Descriptor],
    bundle: &Bundle,
    mut dropped: DroppedFacts,
    decoder: &impl TextDecoder,
) -> DerivedDisplayText {
    if let Some(file_list) = first_file_list(descriptors, bundle, &mut dropped, decoder) {
        return DerivedDisplayText {
            display_text: file_list.display_text,
            kind: rappel_core::Kind::Files,
            file_count: Some(file_list.path_count),
        };
    }

    if let Some((descriptor, dimensions)) = first_image(descriptors, bundle, &mut dropped) {
        return DerivedDisplayText {
            display_text: image_display_text(descriptor, dimensions),
            kind: rappel_core::Kind::Image,
            file_count: None,
        };
    }

    if let Some(text) = first_plain_text(descriptors, bundle, &mut dropped, decoder) {
        return DerivedDisplayText {
            display_text: text,
            kind: rappel_core::Kind::Text,
            file_count: None,
        };
    }

    if let Some(descriptor) = first_rich_text(descriptors) {
        return DerivedDisplayText {
            display_text: capped_label(&descriptor.label()).into_owned(),
            kind: rappel_core::Kind::RichText,
            file_count: None,
        };
    }

    DerivedDisplayText {
        display_text: summarise_labels(descriptors),
        kind: rappel_core::Kind::Other,
        file_count: None,
    }
}

/// Assembles one clipboard observation into a capture, or `None` when it
/// carries neither Representations nor Display text.
pub(crate) fn capture_from(
    source: &mut impl ClipboardSource,
    decoder: &impl TextDecoder,
    size_budget: SizeBudget,
) -> Option<CapturedContent> {
    let descriptors = source.descriptors();
    let recorded_descriptors = &descriptors[..descriptors.len().min(MAX_REPRESENTATIONS)];
    let mut dropped = DroppedFacts::new(recorded_descriptors.len());
    let (bundle, fingerprint) = {
        let mut recorder = Recorder::new(|descriptor| source.read(descriptor), size_budget);
        let recorded: Vec<Representation> = recorded_descriptors
            .iter()
            .enumerate()
            .map(|(index, descriptor)| {
                recorder.record_with_dropped(descriptor, |descriptor, block| {
                    dropped.record(index, descriptor, block, decoder);
                })
            })
            .collect();
        (Bundle::new(recorded), recorder.finish())
    };
    let derived = derive_display_text(recorded_descriptors, &bundle, dropped, decoder);
    if bundle.is_empty() && derived.display_text.is_empty() {
        return None;
    }
    Some(CapturedContent::new(
        derived.display_text,
        derived.kind,
        bundle,
        derived.file_count,
        fingerprint,
    ))
}

/// One format's block as the restore writes it.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) enum WriteOp {
    /// Writes one format's block.
    Set { format_id: u32, bytes: Arc<[u8]> },
}

/// Plans the writes that restore one capture.
///
/// A capture with nothing restorable plans nothing, and no write is ever planned
/// empty. Otherwise one write is planned per Representation in recorded order,
/// carrying the same shared buffer the content's Bundle holds rather than a
/// copy. A Kind Text capture with no retained plain-text Representation gains its
/// Display text as a final `CF_UNICODETEXT` write.
pub(crate) fn restore_plan(content: &CapturedContent) -> Vec<WriteOp> {
    if !content.is_restorable() {
        return Vec::new();
    }
    let mut plan: Vec<WriteOp> = content
        .bundle()
        .iter()
        .filter_map(|representation| {
            let bytes = representation.bytes()?;
            Some(WriteOp::Set {
                format_id: representation.format_id(),
                bytes: Arc::clone(bytes),
            })
        })
        .collect();
    let retains_plain_text = content.bundle().iter().any(|representation| {
        is_plain_text_format(representation.format_id()) && representation.is_retained()
    });
    if content.kind() == Kind::Text
        && !retains_plain_text
        && let Some(bytes) = unicode_text_block(content.display_text())
    {
        plan.push(WriteOp::Set {
            format_id: CF_UNICODETEXT,
            bytes,
        });
    }
    plan
}

/// Whether a format id is one of the plain-text formats.
fn is_plain_text_format(format_id: u32) -> bool {
    plain_text_rank(format_id).is_some()
}

/// The preference position of a plain-text format, lower being preferred.
fn plain_text_rank(format_id: u32) -> Option<usize> {
    PLAIN_TEXT_FORMATS.iter().position(|&id| id == format_id)
}

/// Encodes text as UTF-16LE with a trailing NUL unit, the `CF_UNICODETEXT`
/// convention, or nothing when the text is empty.
fn unicode_text_block(text: &str) -> Option<Arc<[u8]>> {
    if text.is_empty() {
        return None;
    }
    let units = text.encode_utf16().chain(std::iter::once(0));
    Some(Arc::from(
        units.flat_map(u16::to_le_bytes).collect::<Vec<u8>>(),
    ))
}

/// The first readable `CF_HDROP` block whose list holds at least one path.
fn first_file_list(
    descriptors: &[Descriptor],
    bundle: &Bundle,
    dropped: &mut DroppedFacts,
    decoder: &impl TextDecoder,
) -> Option<FileListSummary> {
    for (index, descriptor) in descriptors.iter().enumerate() {
        if descriptor.role() != FormatRole::Content || descriptor.id != CF_HDROP {
            continue;
        }
        if let Some(file_list) = dropped.take_file_list(index) {
            return Some(file_list);
        }
        if let Some(block) = bundle.get(index).and_then(Representation::bytes)
            && let Some(file_list) = parse_dropfiles(block, decoder)
        {
            return Some(file_list);
        }
    }
    None
}

/// The first image whose header parses, else the first image whose block was
/// readable.
///
/// A refused read never supplies the branch, so it falls through to the next
/// rule instead of naming an image Rappel could not inspect.
fn first_image<'a>(
    descriptors: &'a [Descriptor],
    bundle: &Bundle,
    dropped: &mut DroppedFacts,
) -> Option<(&'a Descriptor, Option<(u32, u32)>)> {
    let mut first_readable = None;
    for (index, descriptor) in descriptors.iter().enumerate() {
        if descriptor.role() != FormatRole::Content {
            continue;
        }
        let Some(format) = descriptor.image_format() else {
            continue;
        };
        let dimensions = if let Some(dimensions) = dropped.take_image(index) {
            dimensions
        } else if let Some(block) = bundle.get(index).and_then(Representation::bytes) {
            parse_image_dimensions(format, block)
        } else {
            continue;
        };
        if let Some(dimensions) = dimensions {
            return Some((descriptor, Some(dimensions)));
        }
        first_readable.get_or_insert(descriptor);
    }
    first_readable.map(|descriptor| (descriptor, None))
}

/// The first non-empty text block: Unicode anywhere in the list first, then
/// ANSI, so an available `CF_UNICODETEXT` wins wherever it sits.
fn first_plain_text(
    descriptors: &[Descriptor],
    bundle: &Bundle,
    dropped: &mut DroppedFacts,
    decoder: &impl TextDecoder,
) -> Option<String> {
    for id in PLAIN_TEXT_FORMATS {
        for (index, descriptor) in descriptors.iter().enumerate() {
            if descriptor.role() != FormatRole::Content || descriptor.id != id {
                continue;
            }
            if let Some(text) = dropped.take_text(index) {
                return Some(text);
            }
            if let Some(block) = bundle.get(index).and_then(Representation::bytes)
                && let Some(text) = decode_plain_text(id, block, decoder)
            {
                return Some(text);
            }
        }
    }
    None
}

/// The first recorded HTML or RTF content format: HTML before RTF.
fn first_rich_text(descriptors: &[Descriptor]) -> Option<&Descriptor> {
    ["HTML Format", "Rich Text Format"]
        .into_iter()
        .find_map(|name| {
            descriptors.iter().find(|descriptor| {
                descriptor.role() == FormatRole::Content
                    && descriptor
                        .name
                        .as_deref()
                        .is_some_and(|recorded| recorded.eq_ignore_ascii_case(name))
            })
        })
}

/// Joins every distinct label in recorded order for the fallback rule,
/// capped to the Display-text cap.
fn summarise_labels(descriptors: &[Descriptor]) -> String {
    let mut labels: Vec<String> = Vec::new();
    for descriptor in descriptors {
        let label = descriptor.label();
        if !labels.contains(&label) {
            labels.push(label);
        }
    }
    join_with_cap(labels.iter().map(String::as_str), DISPLAY_SEPARATOR, |_| {
        format!("{DISPLAY_SEPARATOR}…")
    })
}

/// Whether a segment of `segment_len` bytes still fits under the cap once
/// `separator` is appended to `text`.
fn fits_with_separator(text: &str, separator: &str, segment_len: usize) -> bool {
    text.len() + separator.len() + segment_len <= DISPLAY_TEXT_CAP
}

/// Joins segments under the cap, always keeping the first (ellipsised when it
/// alone overruns), and inserting `separator` between kept segments while
/// counting it against the cap. When some were dropped the rule's own omission
/// suffix is appended, which the cap does not budget.
fn join_with_cap<'a>(
    segments: impl IntoIterator<Item = &'a str>,
    separator: &str,
    omitted_suffix: impl FnOnce(usize) -> String,
) -> String {
    let segments: Vec<&str> = segments.into_iter().collect();
    let mut text = String::new();
    let mut shown = 0;
    for (index, segment) in segments.iter().enumerate() {
        if index == 0 {
            if segment.len() <= DISPLAY_TEXT_CAP {
                text.push_str(segment);
            } else {
                text.push_str(&ellipsise(segment, DISPLAY_TEXT_CAP));
            }
            shown = 1;
            continue;
        }
        if !fits_with_separator(&text, separator, segment.len()) {
            break;
        }
        text.push_str(separator);
        text.push_str(segment);
        shown += 1;
    }
    let omitted = segments.len() - shown;
    if omitted > 0 {
        text.push_str(&omitted_suffix(omitted));
    }
    text
}

/// A single label capped to the Display-text cap.
fn capped_label(label: &str) -> Cow<'_, str> {
    if label.len() > DISPLAY_TEXT_CAP {
        Cow::Owned(ellipsise(label, DISPLAY_TEXT_CAP))
    } else {
        Cow::Borrowed(label)
    }
}

/// Cuts text to fit `cap` bytes including a trailing ellipsis, on a UTF-8
/// character boundary.
fn ellipsise(text: &str, cap: usize) -> String {
    let mut end = cap.saturating_sub('…'.len_utf8()).min(text.len());
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    let mut result = String::with_capacity(end + '…'.len_utf8());
    result.push_str(&text[..end]);
    result.push('…');
    result
}

/// Decodes a plain-text block by its format's encoding.
fn decode_plain_text(format_id: u32, bytes: &[u8], decoder: &impl TextDecoder) -> Option<String> {
    if format_id == CF_UNICODETEXT {
        return decode_unicode_text(bytes);
    }
    let code_page = match format_id {
        CF_TEXT => CodePage::Ansi,
        CF_OEMTEXT => CodePage::Oem,
        _ => return None,
    };
    decode_code_page_text(bytes, code_page, decoder)
}

/// Decodes UTF-16LE text up to the first NUL unit, ignoring an odd trailing
/// byte and any padding after the terminator.
fn decode_unicode_text(bytes: &[u8]) -> Option<String> {
    let pairs = bytes.as_chunks::<2>().0;
    let end = pairs
        .iter()
        .position(|pair| u16::from_le_bytes(*pair) == 0)
        .unwrap_or(pairs.len());
    let visible = &pairs[..end];
    if visible.is_empty() {
        return None;
    }
    let units = || visible.iter().map(|pair| u16::from_le_bytes(*pair));
    let capacity = decoded_utf16_len(units());
    let text = decode_utf16_units(units(), capacity);
    (!text.is_empty()).then_some(text)
}

/// The UTF-8 byte length of UTF-16 units decoded with replacement characters
/// for unpaired surrogates.
pub(crate) fn decoded_utf16_len(units: impl Iterator<Item = u16>) -> usize {
    char::decode_utf16(units)
        .map(|decoded| decoded.unwrap_or(char::REPLACEMENT_CHARACTER).len_utf8())
        .sum()
}

/// Decodes UTF-16 units into a string pre-sized to their exact UTF-8 length.
pub(crate) fn decode_utf16_units(units: impl Iterator<Item = u16>, capacity: usize) -> String {
    let mut text = String::with_capacity(capacity);
    for decoded in char::decode_utf16(units) {
        text.push(decoded.unwrap_or(char::REPLACEMENT_CHARACTER));
    }
    text
}

/// Decodes legacy text up to the first NUL byte through the system code page.
fn decode_code_page_text(
    bytes: &[u8],
    code_page: CodePage,
    decoder: &impl TextDecoder,
) -> Option<String> {
    let end = bytes
        .iter()
        .position(|&byte| byte == 0)
        .unwrap_or(bytes.len());
    if end == 0 {
        return None;
    }
    let text = decoder.decode(&bytes[..end], code_page);
    (!text.is_empty()).then_some(text)
}

/// The PNG file signature.
const PNG_SIGNATURE: [u8; 8] = [0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A];

/// Renders an image label, with the size segment only for measured
/// dimensions.
fn image_display_text(descriptor: &Descriptor, dimensions: Option<(u32, u32)>) -> String {
    let label = descriptor.label();
    let label = capped_label(&label);
    match dimensions {
        Some((width, height)) if width != 0 && height != 0 => {
            format!("{IMAGE_DISPLAY_PREFIX}Image: {width}×{height}, {label}")
        }
        _ => format!("{IMAGE_DISPLAY_PREFIX}Image: {label}"),
    }
}

/// Reads the dimensions using the parser for the format's own encoding.
fn parse_image_dimensions(format: ImageFormat, block: &[u8]) -> Option<(u32, u32)> {
    match format {
        ImageFormat::Dib => parse_dib_dimensions(block),
        ImageFormat::Png => parse_png_dimensions(block),
    }
}

/// Reads a DIB's width and height; a top-down bitmap's negative height is
/// made absolute.
///
/// PNG bytes are rejected here even though their first DWORD would look like a
/// huge header size.
fn parse_dib_dimensions(block: &[u8]) -> Option<(u32, u32)> {
    if block.starts_with(&PNG_SIGNATURE) {
        return None;
    }
    let header_size = u32::from_le_bytes(block.get(0..4)?.try_into().ok()?);
    match header_size {
        12 => {
            let width = u16::from_le_bytes(block.get(4..6)?.try_into().ok()?);
            let height = u16::from_le_bytes(block.get(6..8)?.try_into().ok()?);
            Some((u32::from(width), u32::from(height)))
        }
        size if size >= 40 => {
            let width = i32::from_le_bytes(block.get(4..8)?.try_into().ok()?);
            let height = i32::from_le_bytes(block.get(8..12)?.try_into().ok()?);
            Some((u32::try_from(width).ok()?, height.unsigned_abs()))
        }
        _ => None,
    }
}

/// Reads a PNG's width and height from its `IHDR` chunk.
fn parse_png_dimensions(block: &[u8]) -> Option<(u32, u32)> {
    if block.len() < 24 || !block.starts_with(&PNG_SIGNATURE) {
        return None;
    }
    let ihdr_length = u32::from_be_bytes(block.get(8..12)?.try_into().ok()?);
    if ihdr_length != 13 || block.get(12..16)? != b"IHDR" {
        return None;
    }
    let width = u32::from_be_bytes(block.get(16..20)?.try_into().ok()?);
    let height = u32::from_be_bytes(block.get(20..24)?.try_into().ok()?);
    (width != 0 && height != 0).then_some((width, height))
}

/// Parses a `DROPFILES` block into a pre-rendered file list.
///
/// Returns `None` when the block is too short for the header, the recorded
/// list offset points inside that header or past the block, or no path
/// parses; a truncated final string is dropped rather than guessed at.
fn parse_dropfiles(block: &[u8], decoder: &impl TextDecoder) -> Option<FileListSummary> {
    if block.len() < DROPFILES_HEADER_SIZE {
        return None;
    }
    let offset = usize::try_from(u32::from_le_bytes(block.get(0..4)?.try_into().ok()?)).ok()?;
    if offset < DROPFILES_HEADER_SIZE || offset > block.len() {
        return None;
    }
    let wide = u32::from_le_bytes(block.get(16..20)?.try_into().ok()?) != 0;
    let list = block.get(offset..)?;
    if wide {
        parse_wide_paths(list)
    } else {
        parse_ansi_paths(list, decoder)
    }
}

/// Streams UTF-16LE, double-NUL-terminated path strings out of a file list.
fn parse_wide_paths(bytes: &[u8]) -> Option<FileListSummary> {
    let pairs = bytes.as_chunks::<2>().0;
    let mut list = FileListBuilder::new();
    let mut start = 0;
    for (index, pair) in pairs.iter().enumerate() {
        if u16::from_le_bytes(*pair) != 0 {
            continue;
        }
        if index == start {
            break;
        }
        list.add_wide(&pairs[start..index]);
        start = index + 1;
    }
    list.finish()
}

/// Streams ANSI, double-NUL-terminated path strings out of a file list.
fn parse_ansi_paths(bytes: &[u8], decoder: &impl TextDecoder) -> Option<FileListSummary> {
    let mut list = FileListBuilder::new();
    let mut start = 0;
    for (index, &byte) in bytes.iter().enumerate() {
        if byte != 0 {
            continue;
        }
        if index == start {
            break;
        }
        list.add_ansi(&bytes[start..index], decoder);
        start = index + 1;
    }
    list.finish()
}

/// Builds a capped file-list Display text while scanning paths once.
///
/// The cap bounds the joined path text including its line breaks; the File or
/// Files prefix never counts against it. The first path is always kept,
/// ellipsised when it alone overruns the cap; later paths are kept only while
/// they fit, after which paths are counted but never decoded or allocated.
struct FileListBuilder {
    body: String,
    path_count: usize,
    shown: usize,
    keep_more: bool,
}

impl FileListBuilder {
    fn new() -> Self {
        Self {
            body: String::new(),
            path_count: 0,
            shown: 0,
            keep_more: true,
        }
    }

    fn add_ansi(&mut self, path: &[u8], decoder: &impl TextDecoder) {
        self.add_path(
            || decoder.decoded_len(path, CodePage::Ansi),
            || decoder.decode(path, CodePage::Ansi),
        );
    }

    fn add_wide(&mut self, units: &[[u8; 2]]) {
        self.add_path(|| wide_utf8_len(units), || decode_wide_units(units));
    }

    fn add_path(&mut self, decoded_len: impl FnOnce() -> usize, decode: impl FnOnce() -> String) {
        let is_first = self.path_count == 0;
        self.path_count += 1;
        if is_first {
            let path = decode();
            if path.len() <= DISPLAY_TEXT_CAP {
                self.body.push_str(&path);
            } else {
                self.body.push_str(&ellipsise(&path, DISPLAY_TEXT_CAP));
            }
            self.shown = 1;
            return;
        }
        if !self.keep_more {
            return;
        }
        if !fits_with_separator(&self.body, DISPLAY_LINE_BREAK, 0) {
            self.keep_more = false;
            return;
        }
        let length = decoded_len();
        if !fits_with_separator(&self.body, DISPLAY_LINE_BREAK, length) {
            self.keep_more = false;
            return;
        }
        let path = decode();
        self.body.push_str(DISPLAY_LINE_BREAK);
        self.body.push_str(&path);
        self.shown += 1;
    }

    fn finish(self) -> Option<FileListSummary> {
        if self.path_count == 0 {
            return None;
        }
        let prefix = if self.path_count == 1 {
            FILE_DISPLAY_PREFIX
        } else {
            FILES_DISPLAY_PREFIX
        };
        let omitted = self.path_count - self.shown;
        let mut display_text = String::with_capacity(prefix.len() + self.body.len());
        display_text.push_str(prefix);
        display_text.push_str(&self.body);
        if omitted > 0 {
            display_text.push_str(DISPLAY_LINE_BREAK);
            display_text.push_str(&format!("and {omitted} more"));
        }
        Some(FileListSummary {
            display_text,
            path_count: self.path_count,
        })
    }
}

fn wide_utf8_len(units: &[[u8; 2]]) -> usize {
    decoded_utf16_len(units.iter().map(|pair| u16::from_le_bytes(*pair)))
}

fn decode_wide_units(units: &[[u8; 2]]) -> String {
    decode_utf16_units(
        units.iter().map(|pair| u16::from_le_bytes(*pair)),
        wide_utf8_len(units),
    )
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::collections::BTreeMap;
    use std::time::Duration;

    use rappel_core::{Capture, Picker, RecencyTime, Settings};

    use super::*;

    /// Deterministic test decoder: ASCII is unchanged and the two code pages
    /// map non-ASCII bytes to distinct characters.
    #[derive(Clone, Copy)]
    struct FakeDecoder;

    impl FakeDecoder {
        fn decoded_char(byte: u8, code_page: CodePage) -> char {
            match byte {
                0x80 => match code_page {
                    CodePage::Ansi => '€',
                    CodePage::Oem => 'Ç',
                },
                0xE9 => match code_page {
                    CodePage::Ansi => 'é',
                    CodePage::Oem => 'Θ',
                },
                byte if byte < 0x80 => char::from(byte),
                byte => match code_page {
                    CodePage::Ansi => char::from_u32(0x100 + u32::from(byte)).expect("valid char"),
                    CodePage::Oem => char::from_u32(0x200 + u32::from(byte)).expect("valid char"),
                },
            }
        }
    }

    impl TextDecoder for FakeDecoder {
        fn decode(&self, bytes: &[u8], code_page: CodePage) -> String {
            bytes
                .iter()
                .map(|&byte| Self::decoded_char(byte, code_page))
                .collect()
        }

        fn decoded_len(&self, bytes: &[u8], code_page: CodePage) -> usize {
            bytes
                .iter()
                .map(|&byte| Self::decoded_char(byte, code_page).len_utf8())
                .sum()
        }
    }

    /// Records every decoder call while two code pages stay distinct.
    #[derive(Default)]
    struct RecordingDecoder {
        decoded: RefCell<Vec<(Vec<u8>, CodePage)>>,
        measured: RefCell<Vec<(Vec<u8>, CodePage)>>,
    }

    impl RecordingDecoder {
        fn decoded_calls(&self) -> Vec<(Vec<u8>, CodePage)> {
            self.decoded.borrow().clone()
        }

        fn measured_calls(&self) -> Vec<(Vec<u8>, CodePage)> {
            self.measured.borrow().clone()
        }
    }

    impl TextDecoder for RecordingDecoder {
        fn decode(&self, bytes: &[u8], code_page: CodePage) -> String {
            self.decoded.borrow_mut().push((bytes.to_vec(), code_page));
            FakeDecoder.decode(bytes, code_page)
        }

        fn decoded_len(&self, bytes: &[u8], code_page: CodePage) -> usize {
            self.measured.borrow_mut().push((bytes.to_vec(), code_page));
            FakeDecoder.decoded_len(bytes, code_page)
        }
    }

    fn descriptor(id: u32) -> Descriptor {
        Descriptor {
            id,
            name: None,
            size: SizeState::Unknown,
        }
    }

    fn named(id: u32, name: &str) -> Descriptor {
        Descriptor {
            id,
            name: Some(name.to_owned()),
            size: SizeState::Unknown,
        }
    }

    fn with_state(id: u32, name: &str, size: SizeState) -> Descriptor {
        Descriptor {
            id,
            name: Some(name.to_owned()),
            size,
        }
    }

    fn sized(id: u32, name: &str, size: u64) -> Descriptor {
        with_state(id, name, SizeState::Known(size))
    }

    /// Runs the one-pass capture for a display test, inferring a size state for
    /// descriptors whose test blocks have no explicit size, and returns only the
    /// derived display result.
    fn derive(recorded: &[Descriptor], blocks: &[(u32, Arc<[u8]>)]) -> DerivedDisplayText {
        derive_with(recorded, blocks, &FakeDecoder)
    }

    fn derive_with(
        recorded: &[Descriptor],
        blocks: &[(u32, Arc<[u8]>)],
        decoder: &impl TextDecoder,
    ) -> DerivedDisplayText {
        let descriptors: Vec<Descriptor> = recorded
            .iter()
            .map(|descriptor| {
                if descriptor.size != SizeState::Unknown {
                    return descriptor.clone();
                }
                let Some((_, block)) = blocks.iter().find(|(id, _)| *id == descriptor.id) else {
                    return descriptor.clone();
                };
                let size = if block.is_empty() {
                    SizeState::Zero
                } else {
                    SizeState::Known(block.len() as u64)
                };
                Descriptor {
                    size,
                    ..descriptor.clone()
                }
            })
            .collect();
        let mut source = fake_source(descriptors, blocks.to_vec());
        match capture_from(&mut source, decoder, SizeBudget::default()) {
            Some(captured) => DerivedDisplayText {
                display_text: captured.display_text().to_owned(),
                kind: captured.kind(),
                file_count: captured.file_count(),
            },
            None => DerivedDisplayText {
                display_text: String::new(),
                kind: rappel_core::Kind::Other,
                file_count: None,
            },
        }
    }

    fn dropfiles(list: &[u8], wide: bool) -> Arc<[u8]> {
        let mut block = vec![0u8; DROPFILES_HEADER_SIZE];
        block[0..4].copy_from_slice(&(DROPFILES_HEADER_SIZE as u32).to_le_bytes());
        block[16..20].copy_from_slice(&u32::from(wide).to_le_bytes());
        block.extend_from_slice(list);
        Arc::from(block)
    }

    fn ansi_dropfiles_bytes(paths: &[&[u8]]) -> Arc<[u8]> {
        let mut list = Vec::new();
        for path in paths {
            list.extend_from_slice(path);
            list.push(0);
        }
        list.push(0);
        dropfiles(&list, false)
    }

    fn ansi_dropfiles(paths: &[&str]) -> Arc<[u8]> {
        let paths: Vec<&[u8]> = paths.iter().map(|path| path.as_bytes()).collect();
        ansi_dropfiles_bytes(&paths)
    }

    fn wide_dropfiles(paths: &[&str]) -> Arc<[u8]> {
        let mut list = Vec::new();
        for path in paths {
            list.extend(path.encode_utf16().flat_map(u16::to_le_bytes));
            list.extend([0, 0]);
        }
        list.extend([0, 0]);
        dropfiles(&list, true)
    }

    fn utf16(text: &str) -> Arc<[u8]> {
        Arc::from(
            text.encode_utf16()
                .flat_map(u16::to_le_bytes)
                .collect::<Vec<u8>>(),
        )
    }

    fn utf16_nul(text: &str) -> Arc<[u8]> {
        let mut block = utf16(text).to_vec();
        block.extend_from_slice(&[0, 0]);
        Arc::from(block)
    }

    fn representation(format_id: u32, label: &str, bytes: Option<&[u8]>) -> Representation {
        let size = bytes.map(|bytes| bytes.len() as u64);
        let descriptor = Descriptor {
            id: format_id,
            name: Some(label.to_owned()),
            size: match size {
                None => SizeState::Unknown,
                Some(0) => SizeState::Zero,
                Some(length) => SizeState::Known(length),
            },
        };
        descriptor.representation(label.to_owned(), size, bytes.map(Arc::from))
    }

    fn captured(
        display_text: &str,
        kind: Kind,
        formats: &[(u32, &str, Option<&[u8]>)],
    ) -> CapturedContent {
        captured_from(
            display_text,
            kind,
            formats
                .iter()
                .map(|(format_id, label, bytes)| representation(*format_id, label, *bytes))
                .collect(),
        )
    }

    fn captured_from(
        display_text: &str,
        kind: Kind,
        representations: Vec<Representation>,
    ) -> CapturedContent {
        CapturedContent::new(
            display_text,
            kind,
            Bundle::new(representations),
            None,
            ContentFingerprint::of_display_text(display_text),
        )
    }

    fn set(format_id: u32, bytes: &[u8]) -> WriteOp {
        WriteOp::Set {
            format_id,
            bytes: Arc::from(bytes),
        }
    }

    fn only_write(plan: &[WriteOp]) -> (u32, &Arc<[u8]>) {
        let [WriteOp::Set { format_id, bytes }] = plan else {
            panic!("one write is planned, got {plan:?}");
        };
        (*format_id, bytes)
    }

    #[test]
    fn a_text_entry_without_a_text_representation_appends_the_display_text() {
        let content = captured(
            "hello",
            Kind::Text,
            &[(0xC000, "HTML Format", Some(&b"<p>hello</p>"[..]))],
        );

        assert_eq!(
            restore_plan(&content),
            vec![
                set(0xC000, b"<p>hello</p>"),
                set(CF_UNICODETEXT, &utf16_nul("hello")),
            ]
        );
    }

    #[test]
    fn a_representation_without_bytes_plans_no_write() {
        let content = captured(
            "display",
            Kind::Other,
            &[
                (CF_TEXT, "CF_TEXT", Some(&b"body"[..])),
                (0xC000, "PNG", None),
            ],
        );

        assert_eq!(restore_plan(&content), vec![set(CF_TEXT, b"body")]);
    }

    #[test]
    fn markers_and_locale_are_planned_with_the_rest() {
        let content = captured(
            "display",
            Kind::Other,
            &[
                (0xC000, "Clipboard Viewer Ignore", Some(&b"marker"[..])),
                (CF_LOCALE, "CF_LOCALE", Some(&b"\x09\x04"[..])),
                (CF_TEXT, "CF_TEXT", Some(&b"body"[..])),
            ],
        );

        assert_eq!(
            restore_plan(&content),
            vec![
                set(0xC000, b"marker"),
                set(CF_LOCALE, b"\x09\x04"),
                set(CF_TEXT, b"body"),
            ]
        );
    }

    #[test]
    fn a_text_entry_with_a_retained_text_representation_appends_nothing() {
        for id in PLAIN_TEXT_FORMATS {
            let content = captured("hello", Kind::Text, &[(id, "text", Some(&b"body"[..]))]);

            assert_eq!(
                restore_plan(&content),
                vec![set(id, b"body")],
                "id {id:#06X}"
            );
        }
    }

    #[test]
    fn a_text_entry_whose_text_representation_was_not_retained_appends_the_display_text() {
        let content = captured_from(
            "hello",
            Kind::Text,
            vec![
                Representation::with_role(
                    CF_TEXT,
                    "CF_TEXT",
                    Some(9 * 1024 * 1024),
                    None,
                    FormatRole::Content,
                ),
                Representation::with_role(
                    CF_UNICODETEXT,
                    "CF_UNICODETEXT",
                    Some(9 * 1024 * 1024),
                    None,
                    FormatRole::Content,
                ),
            ],
        );

        assert_eq!(
            restore_plan(&content),
            vec![set(CF_UNICODETEXT, &utf16_nul("hello"))]
        );
    }

    #[test]
    fn an_empty_display_text_plans_no_empty_write() {
        let content = captured("", Kind::Text, &[]);

        assert!(restore_plan(&content).is_empty());
    }

    #[test]
    fn a_view_only_entry_plans_nothing_even_with_a_marker() {
        let content = captured(
            "marker",
            Kind::Other,
            &[(0xC000, "Clipboard Viewer Ignore", Some(&b"marker"[..]))],
        );

        assert!(restore_plan(&content).is_empty());
    }

    #[test]
    fn two_representations_with_the_same_format_id_are_both_planned() {
        let content = captured(
            "display",
            Kind::Other,
            &[
                (0xC000, "PNG", Some(&b"first"[..])),
                (0xC000, "PNG", Some(&b"second"[..])),
            ],
        );

        assert_eq!(
            restore_plan(&content),
            vec![set(0xC000, b"first"), set(0xC000, b"second")]
        );
    }

    #[test]
    fn planned_bytes_share_the_representation_buffer() {
        let block: Arc<[u8]> = Arc::from(&b"shared payload"[..]);
        let content = captured_from(
            "display",
            Kind::Other,
            vec![Representation::with_role(
                0xC000,
                "PNG",
                Some(block.len() as u64),
                Some(Arc::clone(&block)),
                FormatRole::Content,
            )],
        );

        let plan = restore_plan(&content);
        let (_, bytes) = only_write(&plan);
        assert!(
            Arc::ptr_eq(bytes, &block),
            "the plan shares the representation buffer instead of copying it"
        );
    }

    #[test]
    fn the_appended_text_is_utf16le_and_nul_terminated() {
        let content = captured("Hi 😀", Kind::Text, &[]);

        let plan = restore_plan(&content);
        let (format_id, bytes) = only_write(&plan);
        assert_eq!(format_id, CF_UNICODETEXT);
        assert_eq!(bytes, &utf16_nul("Hi 😀"));
        assert_eq!(&bytes[bytes.len() - 2..], &[0, 0]);
    }

    #[test]
    fn the_plan_keeps_recorded_order_across_missing_formats() {
        let content = captured(
            "display",
            Kind::Other,
            &[
                (CF_TEXT, "CF_TEXT", Some(&b"ansi"[..])),
                (0xC000, "PNG", None),
                (CF_HDROP, "CF_HDROP", Some(&b"files"[..])),
            ],
        );

        assert_eq!(
            restore_plan(&content),
            vec![set(CF_TEXT, b"ansi"), set(CF_HDROP, b"files")]
        );
    }

    fn dib(width: i32, height: i32) -> Arc<[u8]> {
        let mut block = Vec::new();
        block.extend_from_slice(&40u32.to_le_bytes());
        block.extend_from_slice(&width.to_le_bytes());
        block.extend_from_slice(&height.to_le_bytes());
        Arc::from(block)
    }

    fn core_dib(width: u16, height: u16) -> Arc<[u8]> {
        let mut block = Vec::new();
        block.extend_from_slice(&12u32.to_le_bytes());
        block.extend_from_slice(&width.to_le_bytes());
        block.extend_from_slice(&height.to_le_bytes());
        Arc::from(block)
    }

    fn png(width: u32, height: u32) -> Arc<[u8]> {
        let mut block = vec![0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A];
        block.extend_from_slice(&13u32.to_be_bytes());
        block.extend_from_slice(b"IHDR");
        block.extend_from_slice(&width.to_be_bytes());
        block.extend_from_slice(&height.to_be_bytes());
        Arc::from(block)
    }

    #[test]
    fn one_ansi_file_path_is_prefixed_as_a_file() {
        let derived = derive(
            &[descriptor(CF_HDROP)],
            &[(CF_HDROP, ansi_dropfiles(&["C:\\Users\\ana\\report.txt"]))],
        );

        assert_eq!(
            derived,
            DerivedDisplayText {
                display_text: "\u{f4a5} File:\nC:\\Users\\ana\\report.txt".to_owned(),
                kind: rappel_core::Kind::Files,
                file_count: Some(1),
            }
        );
    }

    #[test]
    fn ansi_file_paths_decode_with_the_ansi_code_page() {
        let decoder = RecordingDecoder::default();
        let derived = derive_with(
            &[descriptor(CF_HDROP)],
            &[(CF_HDROP, ansi_dropfiles_bytes(&[b"C:\\caf\xE9"]))],
            &decoder,
        );

        assert_eq!(derived.display_text, "\u{f4a5} File:\nC:\\café");
        assert_eq!(derived.file_count, Some(1));
        assert_eq!(
            decoder.decoded_calls(),
            vec![(b"C:\\caf\xE9".to_vec(), CodePage::Ansi)]
        );
    }

    #[test]
    fn wide_file_paths_do_not_use_the_text_decoder() {
        let decoder = RecordingDecoder::default();
        let derived = derive_with(
            &[descriptor(CF_HDROP)],
            &[(CF_HDROP, wide_dropfiles(&["C:\\one.txt"]))],
            &decoder,
        );

        assert_eq!(derived.display_text, "\u{f4a5} File:\nC:\\one.txt");
        assert_eq!(derived.file_count, Some(1));
        assert!(decoder.decoded_calls().is_empty());
        assert!(decoder.measured_calls().is_empty());
    }

    #[test]
    fn two_wide_file_paths_each_take_their_own_line() {
        let derived = derive(
            &[descriptor(CF_HDROP)],
            &[(CF_HDROP, wide_dropfiles(&["C:\\one.txt", "D:\\two.txt"]))],
        );

        assert_eq!(
            derived,
            DerivedDisplayText {
                display_text: "\u{f4a5} Files:\nC:\\one.txt\nD:\\two.txt".to_owned(),
                kind: rappel_core::Kind::Files,
                file_count: Some(2),
            }
        );
    }

    #[test]
    fn three_wide_file_paths_each_take_their_own_line() {
        let derived = derive(
            &[descriptor(CF_HDROP)],
            &[(
                CF_HDROP,
                wide_dropfiles(&["C:\\one.txt", "D:\\two.txt", "E:\\three.txt"]),
            )],
        );

        assert_eq!(
            derived,
            DerivedDisplayText {
                display_text: "\u{f4a5} Files:\nC:\\one.txt\nD:\\two.txt\nE:\\three.txt".to_owned(),
                kind: rappel_core::Kind::Files,
                file_count: Some(3),
            }
        );
    }

    #[test]
    fn a_negative_wide_flag_is_still_a_wide_list() {
        let mut block = wide_dropfiles(&["C:\\one.txt"]).to_vec();
        block[16..20].copy_from_slice(&u32::MAX.to_le_bytes());
        let derived = derive(&[descriptor(CF_HDROP)], &[(CF_HDROP, Arc::from(block))]);

        assert_eq!(derived.display_text, "\u{f4a5} File:\nC:\\one.txt");
        assert_eq!(derived.file_count, Some(1));
    }

    #[test]
    fn a_file_list_offset_inside_the_dropfiles_header_falls_through() {
        let mut block = ansi_dropfiles(&["C:\\a"]).to_vec();
        block[0..4].copy_from_slice(&4u32.to_le_bytes());
        let derived = derive(&[descriptor(CF_HDROP)], &[(CF_HDROP, Arc::from(block))]);

        assert_eq!(derived.display_text, "CF_HDROP");
        assert_eq!(derived.kind, rappel_core::Kind::Other);
        assert_eq!(derived.file_count, None);
    }

    #[test]
    fn a_file_list_offset_past_the_block_falls_through() {
        let mut block = ansi_dropfiles(&["C:\\a"]).to_vec();
        block[0..4].copy_from_slice(&u32::MAX.to_le_bytes());
        let derived = derive(&[descriptor(CF_HDROP)], &[(CF_HDROP, Arc::from(block))]);

        assert_eq!(derived.display_text, "CF_HDROP");
        assert_eq!(derived.kind, rappel_core::Kind::Other);
        assert_eq!(derived.file_count, None);
    }

    #[test]
    fn text_stops_at_the_first_nul() {
        let unicode = derive(
            &[descriptor(CF_UNICODETEXT)],
            &[(CF_UNICODETEXT, utf16("visible\0hidden"))],
        );
        assert_eq!(unicode.display_text, "visible");

        let ansi = derive(
            &[descriptor(CF_TEXT)],
            &[(CF_TEXT, Arc::from(&b"visible\0hidden"[..]))],
        );
        assert_eq!(ansi.display_text, "visible");
    }

    #[test]
    fn unicode_text_keeps_its_exact_content_and_a_surrogate_pair() {
        let mut block = utf16("  Hi 😀\r\n").to_vec();
        block.extend_from_slice(&[0, 0, 0x7F]);
        let derived = derive(
            &[descriptor(CF_UNICODETEXT)],
            &[(CF_UNICODETEXT, Arc::from(block))],
        );

        assert_eq!(
            derived,
            DerivedDisplayText {
                display_text: "  Hi 😀\r\n".to_owned(),
                kind: rappel_core::Kind::Text,
                file_count: None,
            }
        );
    }

    #[test]
    fn an_unpaired_high_surrogate_becomes_a_replacement_character() {
        let block: Arc<[u8]> = Arc::from(&[0x00, 0xD8][..]);
        let derived = derive(&[descriptor(CF_UNICODETEXT)], &[(CF_UNICODETEXT, block)]);

        assert_eq!(derived.display_text, "\u{FFFD}");
    }

    #[test]
    fn an_unpaired_low_surrogate_becomes_a_replacement_character() {
        let block: Arc<[u8]> = Arc::from(&[0x00, 0xDC][..]);
        let derived = derive(&[descriptor(CF_UNICODETEXT)], &[(CF_UNICODETEXT, block)]);

        assert_eq!(derived.display_text, "\u{FFFD}");
    }

    #[test]
    fn a_high_surrogate_followed_by_a_non_low_unit_keeps_the_next_unit() {
        let block: Arc<[u8]> = Arc::from(&[0x00, 0xD8, b'A', 0x00][..]);
        let derived = derive(&[descriptor(CF_UNICODETEXT)], &[(CF_UNICODETEXT, block)]);

        assert_eq!(derived.display_text, "\u{FFFD}A");
    }

    #[test]
    fn ansi_and_oem_text_are_decoded_and_trailing_nuls_are_stripped() {
        for id in [CF_TEXT, CF_OEMTEXT] {
            let derived = derive(
                &[descriptor(id)],
                &[(id, Arc::from(&b"hello world\0\0"[..]))],
            );

            assert_eq!(derived.display_text, "hello world", "id {id:#06X}");
            assert_eq!(derived.kind, rappel_core::Kind::Text, "id {id:#06X}");
            assert_eq!(derived.file_count, None, "id {id:#06X}");
        }
    }

    #[test]
    fn ansi_and_oem_text_use_their_own_code_page() {
        let ansi = derive(
            &[descriptor(CF_TEXT)],
            &[(CF_TEXT, Arc::from(&b"caf\xE9"[..]))],
        );
        assert_eq!(ansi.display_text, "café");

        let oem = derive(
            &[descriptor(CF_OEMTEXT)],
            &[(CF_OEMTEXT, Arc::from(&b"caf\xE9"[..]))],
        );
        assert_eq!(oem.display_text, "cafΘ");
    }

    #[test]
    fn plain_text_is_sliced_before_the_decoder_and_names_its_code_page() {
        let decoder = RecordingDecoder::default();
        let ansi = derive_with(
            &[descriptor(CF_TEXT)],
            &[(CF_TEXT, Arc::from(&b"visible\0hidden"[..]))],
            &decoder,
        );
        assert_eq!(ansi.display_text, "visible");
        assert_eq!(
            decoder.decoded_calls(),
            vec![(b"visible".to_vec(), CodePage::Ansi)]
        );

        let decoder = RecordingDecoder::default();
        let oem = derive_with(
            &[descriptor(CF_OEMTEXT)],
            &[(CF_OEMTEXT, Arc::from(&b"oem\0hidden"[..]))],
            &decoder,
        );
        assert_eq!(oem.display_text, "oem");
        assert_eq!(
            decoder.decoded_calls(),
            vec![(b"oem".to_vec(), CodePage::Oem)]
        );
    }

    #[test]
    fn unicode_text_does_not_use_the_text_decoder() {
        let decoder = RecordingDecoder::default();
        let derived = derive_with(
            &[descriptor(CF_UNICODETEXT)],
            &[(CF_UNICODETEXT, utf16("wide only"))],
            &decoder,
        );

        assert_eq!(derived.display_text, "wide only");
        assert!(decoder.decoded_calls().is_empty());
        assert!(decoder.measured_calls().is_empty());
    }

    #[test]
    fn empty_unicode_text_falls_through_to_ansi_text() {
        let derived = derive(
            &[descriptor(CF_UNICODETEXT), descriptor(CF_TEXT)],
            &[
                (CF_UNICODETEXT, utf16("\0\0")),
                (CF_TEXT, Arc::from(&b"plain"[..])),
            ],
        );

        assert_eq!(derived.display_text, "plain");
        assert_eq!(derived.kind, rappel_core::Kind::Text);
    }

    #[test]
    fn a_refused_unicode_read_falls_through_to_ansi_text() {
        let derived = derive(
            &[descriptor(CF_UNICODETEXT), descriptor(CF_TEXT)],
            &[(CF_TEXT, Arc::from(&b"still here"[..]))],
        );

        assert_eq!(derived.display_text, "still here");
        assert_eq!(derived.kind, rappel_core::Kind::Text);
    }

    #[test]
    fn dib_dimensions_appear_in_the_image_label() {
        let derived = derive(&[descriptor(CF_DIB)], &[(CF_DIB, dib(800, 600))]);

        assert_eq!(
            derived,
            DerivedDisplayText {
                display_text: "\u{f4e5} Image: 800×600, CF_DIB".to_owned(),
                kind: rappel_core::Kind::Image,
                file_count: None,
            }
        );

        let core = derive(&[descriptor(CF_DIB)], &[(CF_DIB, core_dib(32, 24))]);
        assert_eq!(core.display_text, "\u{f4e5} Image: 32×24, CF_DIB");

        let v5 = derive(&[descriptor(CF_DIBV5)], &[(CF_DIBV5, dib(1024, 768))]);
        assert_eq!(v5.display_text, "\u{f4e5} Image: 1024×768, CF_DIBV5");
    }

    #[test]
    fn png_dimensions_appear_in_the_image_label() {
        let derived = derive(&[named(0xC000, "PNG")], &[(0xC000, png(1280, 720))]);

        assert_eq!(
            derived,
            DerivedDisplayText {
                display_text: "\u{f4e5} Image: 1280×720, PNG".to_owned(),
                kind: rappel_core::Kind::Image,
                file_count: None,
            }
        );
    }

    #[test]
    fn a_top_down_dib_height_is_made_absolute() {
        let derived = derive(&[descriptor(CF_DIB)], &[(CF_DIB, dib(800, -600))]);

        assert_eq!(derived.display_text, "\u{f4e5} Image: 800×600, CF_DIB");
    }

    #[test]
    fn a_zero_dimension_drops_the_size_segment() {
        let derived = derive(&[descriptor(CF_DIB)], &[(CF_DIB, dib(0, 600))]);

        assert_eq!(derived.display_text, "\u{f4e5} Image: CF_DIB");
        assert_eq!(derived.kind, rappel_core::Kind::Image);
    }

    fn unsupported_dib() -> Arc<[u8]> {
        let mut block = vec![0u8; 12];
        block[0..4].copy_from_slice(&16u32.to_le_bytes());
        Arc::from(block)
    }

    #[test]
    fn an_unparsable_png_uses_the_label_only_image_shape() {
        let derived = derive(
            &[named(0xC000, "PNG")],
            &[(0xC000, Arc::from(&b"not a png"[..]))],
        );

        assert_eq!(derived.display_text, "\u{f4e5} Image: PNG");
        assert_eq!(derived.kind, rappel_core::Kind::Image);
    }

    #[test]
    fn a_bad_image_header_drops_the_size_segment() {
        let derived = derive(&[descriptor(CF_DIB)], &[(CF_DIB, unsupported_dib())]);

        assert_eq!(derived.display_text, "\u{f4e5} Image: CF_DIB");
    }

    #[test]
    fn a_parsing_image_is_preferred_over_an_earlier_unparsable_one() {
        let derived = derive(
            &[descriptor(CF_DIB), named(0xC000, "PNG")],
            &[(CF_DIB, unsupported_dib()), (0xC000, png(16, 9))],
        );

        assert_eq!(derived.display_text, "\u{f4e5} Image: 16×9, PNG");
    }

    #[test]
    fn the_first_readable_image_is_used_when_no_header_parses() {
        let derived = derive(
            &[descriptor(CF_DIB), descriptor(CF_DIBV5)],
            &[(CF_DIB, unsupported_dib()), (CF_DIBV5, unsupported_dib())],
        );

        assert_eq!(derived.display_text, "\u{f4e5} Image: CF_DIB");
    }

    #[test]
    fn image_is_preferred_over_text() {
        let derived = derive(
            &[descriptor(CF_UNICODETEXT), descriptor(CF_DIB)],
            &[(CF_UNICODETEXT, utf16("alt text")), (CF_DIB, dib(10, 20))],
        );

        assert_eq!(derived.display_text, "\u{f4e5} Image: 10×20, CF_DIB");
        assert_eq!(derived.kind, rappel_core::Kind::Image);
    }

    #[test]
    fn an_unreadable_image_falls_through_to_text() {
        let derived = derive(
            &[descriptor(CF_DIB), descriptor(CF_UNICODETEXT)],
            &[(CF_UNICODETEXT, utf16("present text"))],
        );

        assert_eq!(derived.display_text, "present text");
        assert_eq!(derived.kind, rappel_core::Kind::Text);
    }

    #[test]
    fn html_is_preferred_over_rtf() {
        let derived = derive(
            &[
                named(0xC001, "Rich Text Format"),
                named(0xC000, "HTML Format"),
            ],
            &[],
        );

        assert_eq!(
            derived,
            DerivedDisplayText {
                display_text: "HTML Format".to_owned(),
                kind: rappel_core::Kind::RichText,
                file_count: None,
            }
        );
    }

    #[test]
    fn an_html_only_capture_is_rich_text() {
        let derived = derive(&[named(0xC000, "HTML Format")], &[]);

        assert_eq!(derived.display_text, "HTML Format");
        assert_eq!(derived.kind, rappel_core::Kind::RichText);
    }

    #[test]
    fn plain_text_is_preferred_over_rich_text() {
        let derived = derive(
            &[named(0xC000, "HTML Format"), descriptor(CF_UNICODETEXT)],
            &[(CF_UNICODETEXT, utf16("plain"))],
        );

        assert_eq!(derived.display_text, "plain");
        assert_eq!(derived.kind, rappel_core::Kind::Text);
    }

    #[test]
    fn labels_keep_recorded_order_and_drop_duplicates() {
        let derived = derive(
            &[
                named(0xC000, "Zeta"),
                named(0xC001, "Alpha"),
                named(0xC002, "Zeta"),
                named(0xC003, "Clipboard Viewer Ignore"),
                descriptor(CF_LOCALE),
            ],
            &[],
        );

        assert_eq!(
            derived,
            DerivedDisplayText {
                display_text: "Zeta, Alpha, Clipboard Viewer Ignore, CF_LOCALE".to_owned(),
                kind: rappel_core::Kind::Other,
                file_count: None,
            }
        );
    }

    #[test]
    fn an_empty_file_list_falls_through_to_the_label_summary() {
        let derived = derive(&[descriptor(CF_HDROP)], &[(CF_HDROP, ansi_dropfiles(&[]))]);

        assert_eq!(
            derived,
            DerivedDisplayText {
                display_text: "CF_HDROP".to_owned(),
                kind: rappel_core::Kind::Other,
                file_count: None,
            }
        );
    }

    #[test]
    fn an_unreadable_file_list_falls_through_to_the_label_summary() {
        let derived = derive(&[descriptor(CF_HDROP)], &[]);

        assert_eq!(derived.display_text, "CF_HDROP");
        assert_eq!(derived.kind, rappel_core::Kind::Other);
        assert_eq!(derived.file_count, None);
    }

    #[test]
    fn a_truncated_file_list_falls_through_to_the_label_summary() {
        let derived = derive(
            &[descriptor(CF_HDROP)],
            &[(CF_HDROP, Arc::from(&b"\x14\x00"[..]))],
        );

        assert_eq!(derived.display_text, "CF_HDROP");
        assert_eq!(derived.kind, rappel_core::Kind::Other);
        assert_eq!(derived.file_count, None);
    }

    #[test]
    fn empty_text_falls_through_to_the_label_summary() {
        let derived = derive(
            &[descriptor(CF_UNICODETEXT)],
            &[(CF_UNICODETEXT, utf16("\0\0"))],
        );

        assert_eq!(derived.display_text, "CF_UNICODETEXT");
        assert_eq!(derived.kind, rappel_core::Kind::Other);
    }

    #[test]
    fn no_descriptors_yields_an_empty_other_capture() {
        assert_eq!(
            derive(&[], &[]),
            DerivedDisplayText {
                display_text: String::new(),
                kind: rappel_core::Kind::Other,
                file_count: None,
            }
        );
    }

    #[test]
    fn an_over_cap_file_list_keeps_the_first_path_and_says_how_many_more() {
        let first = "a".repeat(40 * 1024);
        let second = "b".repeat(40 * 1024);
        let derived = derive(
            &[descriptor(CF_HDROP)],
            &[(
                CF_HDROP,
                ansi_dropfiles(&[first.as_str(), second.as_str(), "third"]),
            )],
        );

        assert_eq!(
            derived.display_text,
            format!("\u{f4a5} Files:\n{first}\nand 2 more")
        );
        assert_eq!(derived.kind, rappel_core::Kind::Files);
        assert_eq!(derived.file_count, Some(3));
    }

    #[test]
    fn an_oversized_first_path_is_ellipsised_within_the_cap() {
        let first = "a".repeat(DISPLAY_TEXT_CAP + 100);
        let derived = derive(
            &[descriptor(CF_HDROP)],
            &[(CF_HDROP, ansi_dropfiles(&[first.as_str(), "second"]))],
        );

        let body = derived
            .display_text
            .strip_suffix("\nand 1 more")
            .expect("an omission suffix");
        assert_eq!(
            body,
            format!(
                "\u{f4a5} Files:\n{}…",
                "a".repeat(DISPLAY_TEXT_CAP - '…'.len_utf8())
            )
        );
        assert_eq!(derived.file_count, Some(2));
    }

    #[test]
    fn an_oversized_first_path_is_ellipsised_on_a_char_boundary() {
        let first = "é".repeat(40 * 1024);
        let derived = derive(
            &[descriptor(CF_HDROP)],
            &[(CF_HDROP, wide_dropfiles(&[first.as_str(), "second"]))],
        );

        let kept = (DISPLAY_TEXT_CAP - '…'.len_utf8()) / 2;
        let body = derived
            .display_text
            .strip_suffix("\nand 1 more")
            .expect("an omission suffix");
        assert_eq!(body, format!("\u{f4a5} Files:\n{}…", "é".repeat(kept)));
        assert_eq!(derived.file_count, Some(2));
    }

    #[test]
    fn a_line_break_between_paths_counts_against_the_path_cap() {
        let first = "a".repeat(DISPLAY_TEXT_CAP - 2);
        let fitting = derive(
            &[descriptor(CF_HDROP)],
            &[(CF_HDROP, ansi_dropfiles(&[first.as_str(), "b"]))],
        );

        assert_eq!(fitting.display_text, format!("\u{f4a5} Files:\n{first}\nb"));
        assert_eq!(fitting.file_count, Some(2));

        let over_cap = derive(
            &[descriptor(CF_HDROP)],
            &[(CF_HDROP, ansi_dropfiles(&[first.as_str(), "bb"]))],
        );

        assert_eq!(
            over_cap.display_text,
            format!("\u{f4a5} Files:\n{first}\nand 1 more")
        );
        assert_eq!(over_cap.file_count, Some(2));
    }

    #[test]
    fn an_over_cap_file_list_keeps_every_path_that_fits_before_omitting_the_rest() {
        let first = "a".repeat(30 * 1024);
        let second = "b".repeat(20 * 1024);
        let third = "c".repeat(20 * 1024);
        let derived = derive(
            &[descriptor(CF_HDROP)],
            &[(
                CF_HDROP,
                ansi_dropfiles(&[first.as_str(), second.as_str(), third.as_str(), "last"]),
            )],
        );

        assert_eq!(
            derived.display_text,
            format!("\u{f4a5} Files:\n{first}\n{second}\nand 2 more")
        );
        assert_eq!(derived.kind, rappel_core::Kind::Files);
        assert_eq!(derived.file_count, Some(4));
    }

    #[test]
    fn a_large_file_list_keeps_a_capped_prefix_and_skips_decoder_work_past_it() {
        const TOTAL: usize = 500;
        const PATH_LEN: usize = 1023;
        let paths: Vec<String> = (0..TOTAL)
            .map(|index| format!("{index:04}{}", "x".repeat(PATH_LEN - 4)))
            .collect();
        let path_bytes: Vec<&[u8]> = paths.iter().map(String::as_bytes).collect();
        let block = ansi_dropfiles_bytes(&path_bytes);
        let decoder = RecordingDecoder::default();
        let derived = derive_with(&[descriptor(CF_HDROP)], &[(CF_HDROP, block)], &decoder);

        let expected_body = paths[..64].join("\n");
        assert_eq!(
            derived.display_text,
            format!("\u{f4a5} Files:\n{expected_body}\nand 436 more")
        );
        assert_eq!(derived.kind, rappel_core::Kind::Files);
        assert_eq!(derived.file_count, Some(TOTAL));

        let decoded = decoder.decoded_calls();
        assert_eq!(decoded.len(), 64);
        for (call, path) in decoded.iter().zip(&paths[..64]) {
            assert_eq!(call.0, path.as_bytes());
            assert_eq!(call.1, CodePage::Ansi);
        }
        let measured = decoder.measured_calls();
        assert_eq!(measured.len(), 64);
        for (call, path) in measured.iter().zip(&paths[1..65]) {
            assert_eq!(call.0, path.as_bytes());
            assert_eq!(call.1, CodePage::Ansi);
        }
    }

    #[test]
    fn a_large_wide_file_list_keeps_a_capped_prefix_and_counts_every_path() {
        const TOTAL: usize = 500;
        const PATH_LEN: usize = 1023;
        let paths: Vec<String> = (0..TOTAL)
            .map(|index| format!("{index:04}{}", "x".repeat(PATH_LEN - 4)))
            .collect();
        let path_refs: Vec<&str> = paths.iter().map(String::as_str).collect();
        let block = wide_dropfiles(&path_refs);
        let derived = derive(&[descriptor(CF_HDROP)], &[(CF_HDROP, block)]);

        let expected_body = paths[..64].join("\n");
        assert_eq!(
            derived.display_text,
            format!("\u{f4a5} Files:\n{expected_body}\nand 436 more")
        );
        assert_eq!(derived.kind, rappel_core::Kind::Files);
        assert_eq!(derived.file_count, Some(TOTAL));
    }

    #[test]
    fn a_file_list_stops_keeping_after_a_later_path_does_not_fit() {
        let first = "a".repeat(DISPLAY_TEXT_CAP - 2);
        let decoder = RecordingDecoder::default();
        let derived = derive_with(
            &[descriptor(CF_HDROP)],
            &[(CF_HDROP, ansi_dropfiles(&[first.as_str(), "bb", "c"]))],
            &decoder,
        );

        assert_eq!(
            derived.display_text,
            format!("\u{f4a5} Files:\n{first}\nand 2 more")
        );
        assert_eq!(derived.file_count, Some(3));

        let decoded = decoder.decoded_calls();
        assert_eq!(decoded.len(), 1);
        assert_eq!(decoded[0].0, first.as_bytes());
        assert_eq!(decoded[0].1, CodePage::Ansi);
        let measured = decoder.measured_calls();
        assert_eq!(measured.len(), 1);
        assert_eq!(measured[0].0, b"bb");
        assert_eq!(measured[0].1, CodePage::Ansi);
    }

    #[test]
    fn ansi_decoded_expansion_counts_against_the_path_budget() {
        let first = "a".repeat(DISPLAY_TEXT_CAP - 4);
        let fitting = derive(
            &[descriptor(CF_HDROP)],
            &[(
                CF_HDROP,
                ansi_dropfiles_bytes(&[first.as_bytes(), &[0x80][..]]),
            )],
        );
        assert_eq!(fitting.display_text, format!("\u{f4a5} Files:\n{first}\n€"));
        assert_eq!(fitting.file_count, Some(2));

        let first = "a".repeat(DISPLAY_TEXT_CAP - 2);
        let over_cap = derive(
            &[descriptor(CF_HDROP)],
            &[(
                CF_HDROP,
                ansi_dropfiles_bytes(&[first.as_bytes(), &[0x80][..], b"z"]),
            )],
        );
        assert_eq!(
            over_cap.display_text,
            format!("\u{f4a5} Files:\n{first}\nand 2 more")
        );
        assert_eq!(over_cap.file_count, Some(3));
    }

    #[test]
    fn truncated_final_file_paths_are_dropped_and_not_counted() {
        let ansi = derive(
            &[descriptor(CF_HDROP)],
            &[(CF_HDROP, dropfiles(b"good\0cut", false))],
        );
        assert_eq!(ansi.display_text, "\u{f4a5} File:\ngood");
        assert_eq!(ansi.file_count, Some(1));

        let only_ansi = derive(
            &[descriptor(CF_HDROP)],
            &[(CF_HDROP, dropfiles(b"cut", false))],
        );
        assert_eq!(only_ansi.display_text, "CF_HDROP");
        assert_eq!(only_ansi.file_count, None);

        let mut wide_list = Vec::new();
        wide_list.extend("good".encode_utf16().flat_map(u16::to_le_bytes));
        wide_list.extend([0, 0]);
        wide_list.extend("cut".encode_utf16().flat_map(u16::to_le_bytes));
        let wide = derive(
            &[descriptor(CF_HDROP)],
            &[(CF_HDROP, dropfiles(&wide_list, true))],
        );
        assert_eq!(wide.display_text, "\u{f4a5} File:\ngood");
        assert_eq!(wide.file_count, Some(1));

        let only_wide_list: Vec<u8> = "cut".encode_utf16().flat_map(u16::to_le_bytes).collect();
        let only_wide = derive(
            &[descriptor(CF_HDROP)],
            &[(CF_HDROP, dropfiles(&only_wide_list, true))],
        );
        assert_eq!(only_wide.display_text, "CF_HDROP");
        assert_eq!(only_wide.file_count, None);
    }

    #[test]
    fn a_wide_file_list_ignores_an_odd_trailing_byte() {
        let mut list: Vec<u8> = "C:\\one.txt"
            .encode_utf16()
            .flat_map(u16::to_le_bytes)
            .collect();
        list.extend([0, 0]);
        list.push(0xAA);
        let derived = derive(
            &[descriptor(CF_HDROP)],
            &[(CF_HDROP, dropfiles(&list, true))],
        );

        assert_eq!(derived.display_text, "\u{f4a5} File:\nC:\\one.txt");
        assert_eq!(derived.file_count, Some(1));
    }

    #[test]
    fn short_malformed_and_offset_at_end_file_lists_fall_through() {
        let short: Arc<[u8]> = Arc::from(vec![0u8; DROPFILES_HEADER_SIZE - 1]);
        let short = derive(&[descriptor(CF_HDROP)], &[(CF_HDROP, short)]);
        assert_eq!(short.display_text, "CF_HDROP");
        assert_eq!(short.file_count, None);

        let mut header = vec![0u8; DROPFILES_HEADER_SIZE];
        header[0..4].copy_from_slice(&(DROPFILES_HEADER_SIZE as u32).to_le_bytes());
        let offset_at_end = derive(&[descriptor(CF_HDROP)], &[(CF_HDROP, Arc::from(header))]);
        assert_eq!(offset_at_end.display_text, "CF_HDROP");
        assert_eq!(offset_at_end.file_count, None);
    }

    #[test]
    fn empty_lone_nul_and_leading_nul_file_lists_fall_through() {
        for block in [
            dropfiles(&[0], false),
            dropfiles(&[0, 0], false),
            dropfiles(b"\0C:\\a\0\0", false),
            dropfiles(&[0, 0], true),
            dropfiles(&[0, 0, 0, 0], true),
        ] {
            let derived = derive(&[descriptor(CF_HDROP)], &[(CF_HDROP, block)]);
            assert_eq!(derived.display_text, "CF_HDROP");
            assert_eq!(derived.kind, rappel_core::Kind::Other);
            assert_eq!(derived.file_count, None);
        }
    }

    #[test]
    fn a_file_list_ignores_bytes_after_an_empty_segment() {
        let ansi = derive(
            &[descriptor(CF_HDROP)],
            &[(CF_HDROP, dropfiles(b"first\0\0second\0", false))],
        );
        assert_eq!(ansi.display_text, "\u{f4a5} File:\nfirst");
        assert_eq!(ansi.file_count, Some(1));

        let mut wide_list = Vec::new();
        wide_list.extend("first".encode_utf16().flat_map(u16::to_le_bytes));
        wide_list.extend([0, 0, 0, 0]);
        wide_list.extend("second".encode_utf16().flat_map(u16::to_le_bytes));
        wide_list.extend([0, 0, 0, 0]);
        let wide = derive(
            &[descriptor(CF_HDROP)],
            &[(CF_HDROP, dropfiles(&wide_list, true))],
        );
        assert_eq!(wide.display_text, "\u{f4a5} File:\nfirst");
        assert_eq!(wide.file_count, Some(1));
    }

    #[test]
    fn a_file_list_capture_skips_decoding_retained_text_formats() {
        let file_block = wide_dropfiles(&["C:\\one.txt"]);
        let text_block: Arc<[u8]> = Arc::from(&b"not shown"[..]);
        let decoder = RecordingDecoder::default();
        let mut source = fake_source(
            vec![
                sized(CF_HDROP, "CF_HDROP", file_block.len() as u64),
                sized(CF_TEXT, "CF_TEXT", text_block.len() as u64),
            ],
            vec![(CF_HDROP, file_block), (CF_TEXT, text_block)],
        );
        let captured =
            capture_from(&mut source, &decoder, SizeBudget::default()).expect("a file capture");

        assert_eq!(captured.display_text(), "\u{f4a5} File:\nC:\\one.txt");
        assert_eq!(captured.file_count(), Some(1));
        assert!(decoder.decoded_calls().is_empty());
        assert!(decoder.measured_calls().is_empty());
    }

    #[test]
    fn an_over_cap_label_summary_ends_with_an_ellipsis() {
        let first = "a".repeat(40 * 1024);
        let second = "b".repeat(40 * 1024);
        let derived = derive(
            &[
                named(0xC000, &first),
                named(0xC001, &second),
                named(0xC002, "third"),
            ],
            &[],
        );

        assert_eq!(derived.display_text, format!("{first}, …"));
        assert_eq!(derived.kind, rappel_core::Kind::Other);
    }

    #[test]
    fn an_oversized_first_label_is_ellipsised_and_reports_omitted_labels() {
        let first = "a".repeat(DISPLAY_TEXT_CAP + 10);
        let derived = derive(&[named(0xC000, &first), named(0xC001, "later")], &[]);

        assert_eq!(
            derived.display_text,
            format!("{}…, …", "a".repeat(DISPLAY_TEXT_CAP - '…'.len_utf8()))
        );
        assert_eq!(derived.kind, rappel_core::Kind::Other);
    }

    #[test]
    fn an_oversized_single_label_is_ellipsised_within_the_budget() {
        let label = "a".repeat(DISPLAY_TEXT_CAP + 1);
        let derived = derive(&[named(0xC000, &label)], &[]);

        assert_eq!(
            derived.display_text,
            format!("{}…", "a".repeat(DISPLAY_TEXT_CAP - '…'.len_utf8()))
        );
    }

    #[test]
    fn an_ellipsised_label_cuts_on_a_char_boundary() {
        let label = "é".repeat(40 * 1024);
        let derived = derive(&[named(0xC000, &label)], &[]);
        let kept = (DISPLAY_TEXT_CAP - '…'.len_utf8()) / 2;

        assert_eq!(derived.display_text, format!("{}…", "é".repeat(kept)));
    }

    #[test]
    fn a_size_or_format_count_never_enters_the_display_text() {
        let image = derive(&[sized(0xC000, "PNG", 12_345_678)], &[(0xC000, png(3, 4))]);
        assert_eq!(image.display_text, "\u{f4e5} Image: 3×4, PNG");

        let labels = derive(
            &[sized(0xC000, "Zeta", 999), sized(0xC001, "Alpha", 4_096)],
            &[],
        );
        assert_eq!(labels.display_text, "Zeta, Alpha");

        let file = derive(
            &[Descriptor {
                id: CF_HDROP,
                name: None,
                size: SizeState::Known(1_024),
            }],
            &[(CF_HDROP, ansi_dropfiles(&["C:\\a"]))],
        );
        assert_eq!(file.display_text, "\u{f4a5} File:\nC:\\a");
        assert_eq!(file.file_count, Some(1));

        let text = derive(
            &[Descriptor {
                id: CF_UNICODETEXT,
                name: None,
                size: SizeState::Known(48),
            }],
            &[(CF_UNICODETEXT, utf16("forty two"))],
        );
        assert_eq!(text.display_text, "forty two");
    }

    #[test]
    fn live_handle_formats_are_denied() {
        for id in [
            CF_BITMAP,
            CF_PALETTE,
            CF_ENHMETAFILE,
            CF_METAFILEPICT,
            CF_OWNERDISPLAY,
        ] {
            assert_eq!(descriptor(id).role(), FormatRole::Denied, "id {id:#06X}");
        }
    }

    #[test]
    fn display_fallback_formats_are_denied() {
        for id in [
            CF_DSPTEXT,
            CF_DSPBITMAP,
            CF_DSPMETAFILEPICT,
            CF_DSPENHMETAFILE,
        ] {
            assert_eq!(descriptor(id).role(), FormatRole::Denied, "id {id:#06X}");
        }
    }

    #[test]
    fn gdi_object_range_is_denied_at_both_ends_and_not_beyond() {
        assert_eq!(descriptor(CF_GDIOBJFIRST).role(), FormatRole::Denied);
        assert_eq!(descriptor(CF_GDIOBJLAST).role(), FormatRole::Denied);
        assert_eq!(descriptor(CF_GDIOBJFIRST - 1).role(), FormatRole::Content);
        assert_eq!(descriptor(CF_GDIOBJLAST + 1).role(), FormatRole::Content);
    }

    #[test]
    fn registered_marker_names_match_in_any_ascii_case() {
        for name in [
            "ExcludeClipboardContentFromMonitorProcessing",
            "excludeclipboardcontentfrommonitorprocessing",
            "EXCLUDECLIPBOARDCONTENTFROMMONITORPROCESSING",
            "Clipboard Viewer Ignore",
            "clipboard viewer ignore",
            "CanIncludeInClipboardHistory",
            "canincludeinclipboardhistory",
            "CANINCLUDEINCLIPBOARDHISTORY",
        ] {
            assert_eq!(
                named(0xC000, name).role(),
                FormatRole::Marker,
                "name {name}"
            );
        }
    }

    #[test]
    fn a_non_marker_registered_name_stays_content() {
        assert_eq!(named(0xC001, "PNG").role(), FormatRole::Content);
        assert_eq!(named(0xC002, "image/png").role(), FormatRole::Content);
    }

    #[test]
    fn locale_is_context_not_marker_and_not_content() {
        assert_eq!(descriptor(CF_LOCALE).role(), FormatRole::Context);
    }

    #[test]
    fn a_registered_cf_locale_name_on_another_id_is_content() {
        for name in ["CF_LOCALE", "cf_locale", "Cf_LoCaLe"] {
            assert_eq!(
                named(0xC000, name).role(),
                FormatRole::Content,
                "name {name}"
            );

            let block: Arc<[u8]> = Arc::from(&b"\x09\x04"[..]);
            let mut source = fake_source(
                vec![sized(0xC000, name, block.len() as u64)],
                vec![(0xC000, Arc::clone(&block))],
            );
            let captured = capture_from(&mut source, &FakeDecoder, SizeBudget::default())
                .expect("a content capture");

            assert!(
                captured.is_restorable(),
                "registered name {name} on another id is content"
            );
            assert_eq!(
                recorded(captured.bundle(), 0xC000).role(),
                FormatRole::Content,
                "name {name}"
            );
            assert_eq!(restore_plan(&captured), vec![set(0xC000, &block)]);
        }
    }

    #[test]
    fn dataobject_names_match_in_any_ascii_case_and_are_content_references() {
        let bytes = [1u8, 2, 3, 4, 5, 6, 7, 8];
        for name in ["DataObject", "dataobject", "DATAOBJECT", "dAtAoBjEcT"] {
            let descriptor = sized(0xC000, name, bytes.len() as u64);
            assert_eq!(descriptor.role(), FormatRole::Content, "name {name}");
            assert!(
                descriptor.is_process_local_reference(),
                "name {name} is a process-local reference"
            );

            let mut source = fake_source(vec![descriptor], vec![(0xC000, Arc::from(&bytes[..]))]);
            let captured = capture_from(&mut source, &FakeDecoder, SizeBudget::default())
                .expect("a DataObject capture");
            let representation = recorded(captured.bundle(), 0xC000);

            assert_eq!(representation.role(), FormatRole::Content, "name {name}");
            assert!(representation.is_process_local_reference(), "name {name}");
            assert!(representation.is_retained(), "name {name}");
            assert!(captured.is_restorable(), "name {name}");
            assert_eq!(
                restore_plan(&captured),
                vec![set(0xC000, &bytes)],
                "name {name}"
            );
        }
    }

    #[test]
    fn ordinary_formats_are_not_process_local_references() {
        for descriptor in [
            descriptor(CF_TEXT),
            named(0xC000, "PNG"),
            named(0xC001, "DataObject Extra"),
            named(0xC002, "HTML Format"),
        ] {
            assert!(
                !descriptor.is_process_local_reference(),
                "format {:#06X} is not a process-local reference",
                descriptor.id
            );
        }
    }

    #[test]
    fn an_id_next_to_a_denied_handle_stays_content() {
        assert_eq!(descriptor(CF_OWNERDISPLAY - 1).role(), FormatRole::Content);
    }

    #[test]
    fn a_registered_name_labels_the_format_verbatim() {
        assert_eq!(named(0xC000, "PNG").label(), "PNG");
        assert_eq!(named(0xC001, "image/png").label(), "image/png");
    }

    #[test]
    fn a_nameless_id_labels_as_its_hex_id() {
        assert_eq!(descriptor(0x1234).label(), "Format 0x1234");
        assert_eq!(descriptor(0x42).label(), "Format 0x0042");
    }

    #[test]
    fn every_tabled_predefined_id_labels_as_its_own_name() {
        for (id, name) in [
            (CF_TEXT, "CF_TEXT"),
            (CF_OEMTEXT, "CF_OEMTEXT"),
            (CF_UNICODETEXT, "CF_UNICODETEXT"),
            (CF_HDROP, "CF_HDROP"),
            (CF_DIB, "CF_DIB"),
            (CF_DIBV5, "CF_DIBV5"),
            (CF_LOCALE, "CF_LOCALE"),
            (CF_BITMAP, "CF_BITMAP"),
            (CF_PALETTE, "CF_PALETTE"),
            (CF_ENHMETAFILE, "CF_ENHMETAFILE"),
            (CF_METAFILEPICT, "CF_METAFILEPICT"),
            (CF_OWNERDISPLAY, "CF_OWNERDISPLAY"),
            (CF_DSPTEXT, "CF_DSPTEXT"),
            (CF_DSPBITMAP, "CF_DSPBITMAP"),
            (CF_DSPMETAFILEPICT, "CF_DSPMETAFILEPICT"),
            (CF_DSPENHMETAFILE, "CF_DSPENHMETAFILE"),
        ] {
            assert_eq!(descriptor(id).label(), name, "id {id:#06X}");
        }
    }

    struct FakeSource {
        descriptors: Vec<Descriptor>,
        blocks: Vec<(u32, Arc<[u8]>)>,
        refused: Vec<u32>,
        read_ids: Vec<u32>,
        read_descriptors: Vec<Descriptor>,
        sequence: Option<u32>,
    }

    impl ClipboardSource for FakeSource {
        fn descriptors(&mut self) -> Vec<Descriptor> {
            self.descriptors.clone()
        }

        fn read(&mut self, descriptor: &Descriptor) -> Option<Arc<[u8]>> {
            let id = descriptor.id;
            self.read_ids.push(id);
            self.read_descriptors.push(descriptor.clone());
            if self.refused.contains(&id) {
                return None;
            }
            self.blocks
                .iter()
                .find(|(block_id, _)| *block_id == id)
                .map(|(_, block)| Arc::clone(block))
        }

        fn sequence(&mut self) -> Option<u32> {
            self.sequence
        }
    }

    fn fake_source(descriptors: Vec<Descriptor>, blocks: Vec<(u32, Arc<[u8]>)>) -> FakeSource {
        FakeSource {
            descriptors,
            blocks,
            refused: Vec::new(),
            read_ids: Vec::new(),
            read_descriptors: Vec::new(),
            sequence: None,
        }
    }

    struct ReleasingSource {
        descriptors: Vec<Descriptor>,
        blocks: BTreeMap<u32, Arc<[u8]>>,
        watched: Option<std::sync::Weak<[u8]>>,
        watched_alive_on_second_read: Option<bool>,
        read_ids: Vec<u32>,
    }

    impl ClipboardSource for ReleasingSource {
        fn descriptors(&mut self) -> Vec<Descriptor> {
            self.descriptors.clone()
        }

        fn read(&mut self, descriptor: &Descriptor) -> Option<Arc<[u8]>> {
            self.read_ids.push(descriptor.id);
            if self.read_ids.len() == 2
                && let Some(watched) = &self.watched
            {
                self.watched_alive_on_second_read = Some(watched.upgrade().is_some());
            }
            self.blocks.remove(&descriptor.id)
        }

        fn sequence(&mut self) -> Option<u32> {
            None
        }
    }

    #[test]
    fn a_fake_source_supplies_canned_blocks_sequence_and_refusals() {
        let block: Arc<[u8]> = Arc::from(&b"\x01\x02"[..]);
        let mut source = fake_source(
            vec![descriptor(CF_TEXT), descriptor(CF_DIB)],
            vec![(CF_TEXT, Arc::clone(&block))],
        );
        source.refused = vec![CF_DIB];
        source.sequence = Some(42);

        assert_eq!(
            source.descriptors(),
            vec![descriptor(CF_TEXT), descriptor(CF_DIB)]
        );
        assert_eq!(source.sequence(), Some(42));
        assert_eq!(source.read(&descriptor(CF_TEXT)), Some(block));
        assert_eq!(source.read(&descriptor(CF_DIB)), None);
    }

    fn retain(
        descriptors: &[Descriptor],
        blocks: &[(u32, Arc<[u8]>)],
        budget_bytes: u64,
    ) -> (Bundle, ContentFingerprint) {
        let (bundle, fingerprint, _) = retain_tracking_reads(descriptors, blocks, budget_bytes);
        (bundle, fingerprint)
    }

    fn retain_tracking_reads(
        descriptors: &[Descriptor],
        blocks: &[(u32, Arc<[u8]>)],
        budget_bytes: u64,
    ) -> (Bundle, ContentFingerprint, Vec<u32>) {
        let mut source = fake_source(descriptors.to_vec(), blocks.to_vec());
        retain_source(&mut source, budget_bytes)
    }

    fn retain_source(
        source: &mut FakeSource,
        budget_bytes: u64,
    ) -> (Bundle, ContentFingerprint, Vec<u32>) {
        let captured =
            capture_from(source, &FakeDecoder, SizeBudget::new(budget_bytes)).expect("a capture");
        let read_ids = std::mem::take(&mut source.read_ids);
        (captured.bundle().clone(), captured.fingerprint(), read_ids)
    }

    fn recorded(bundle: &Bundle, id: u32) -> &Representation {
        bundle
            .iter()
            .find(|representation| representation.format_id() == id)
            .unwrap_or_else(|| panic!("format {id:#06X} is recorded"))
    }

    fn kept_block(bundle: &Bundle, id: u32) -> Option<&[u8]> {
        recorded(bundle, id).bytes().map(AsRef::as_ref)
    }

    #[test]
    fn a_block_within_the_budget_is_retained() {
        let (bundle, _) = retain(
            &[sized(CF_TEXT, "CF_TEXT", 5)],
            &[(CF_TEXT, Arc::from(&b"hello"[..]))],
            SizeBudget::default().bytes(),
        );

        assert_eq!(bundle.len(), 1, "one descriptor is one representation");
        assert_eq!(
            kept_block(&bundle, CF_TEXT),
            Some(&b"hello"[..]),
            "the block is retained"
        );
        assert_eq!(
            recorded(&bundle, CF_TEXT).size(),
            Some(5),
            "the reported size is recorded"
        );
    }

    #[test]
    fn a_block_at_the_one_mib_budget_is_retained() {
        let one_mib = 1024 * 1024;
        let (bundle, _) = retain(
            &[sized(0xC000, "PNG", one_mib as u64)],
            &[(0xC000, Arc::from(vec![0u8; one_mib]))],
            one_mib as u64,
        );

        assert_eq!(
            kept_block(&bundle, 0xC000).map(<[u8]>::len),
            Some(one_mib),
            "a block exactly at the budget is retained"
        );
    }

    #[test]
    fn a_block_one_byte_over_the_budget_is_not_retained() {
        let one_mib = 1024 * 1024;
        let oversized = one_mib + 1;
        let (bundle, _) = retain(
            &[sized(0xC000, "PNG", oversized as u64)],
            &[(0xC000, Arc::from(vec![0u8; oversized]))],
            one_mib as u64,
        );

        assert!(
            kept_block(&bundle, 0xC000).is_none(),
            "a block one byte over the budget is not retained"
        );
        assert_eq!(
            recorded(&bundle, 0xC000).size(),
            Some(oversized as u64),
            "the dropped block keeps its reported size"
        );
    }

    #[test]
    fn an_oversized_text_block_does_not_consume_the_entry_cap() {
        let one_mib = 1024 * 1024;
        let text = CF_UNICODETEXT;
        let png = 0xC000;
        let (bundle, _) = retain(
            &[
                sized(text, "CF_UNICODETEXT", (one_mib + 1) as u64),
                sized(png, "PNG", 4),
            ],
            &[
                (text, Arc::from(vec![0u8; one_mib + 1])),
                (png, Arc::from(&b"\x89PNG"[..])),
            ],
            one_mib as u64,
        );

        assert!(
            kept_block(&bundle, text).is_none(),
            "the oversized text block is not retained"
        );
        assert_eq!(
            kept_block(&bundle, png),
            Some(&b"\x89PNG"[..]),
            "the later small format is still retained"
        );
    }

    #[test]
    fn an_oversized_representation_does_not_starve_later_small_ones() {
        let one_mib = 1024 * 1024;
        let image = CF_DIB;
        let png = 0xC000;
        let text = CF_TEXT;
        let (bundle, _) = retain(
            &[
                sized(image, "CF_DIB", (one_mib + 1) as u64),
                sized(png, "PNG", 4),
                sized(text, "CF_TEXT", 5),
            ],
            &[
                (image, Arc::from(vec![0u8; one_mib + 1])),
                (png, Arc::from(&b"\x89PNG"[..])),
                (text, Arc::from(&b"hello"[..])),
            ],
            one_mib as u64,
        );

        assert_eq!(bundle.len(), 3, "every descriptor is still recorded");
        assert!(
            kept_block(&bundle, image).is_none(),
            "the oversized image is not retained"
        );
        assert_eq!(
            kept_block(&bundle, png),
            Some(&b"\x89PNG"[..]),
            "the first later small format is retained"
        );
        assert_eq!(
            kept_block(&bundle, text),
            Some(&b"hello"[..]),
            "the second later small format is retained too"
        );
    }

    #[test]
    fn recorded_order_is_preserved() {
        let ids = [CF_TEXT, 0xC000, CF_HDROP];
        let (bundle, _) = retain(
            &[
                sized(CF_TEXT, "CF_TEXT", 2),
                sized(0xC000, "PNG", 4),
                sized(CF_HDROP, "CF_HDROP", 3),
            ],
            &[
                (CF_TEXT, Arc::from(&b"ok"[..])),
                (0xC000, Arc::from(&b"\x89PNG"[..])),
                (CF_HDROP, Arc::from(&b"abc"[..])),
            ],
            SizeBudget::default().bytes(),
        );

        let recorded_ids: Vec<u32> = bundle
            .iter()
            .map(|representation| representation.format_id())
            .collect();
        assert_eq!(
            recorded_ids, ids,
            "representations keep recorded enumeration order"
        );
    }

    #[test]
    fn only_the_first_two_hundred_and_fifty_six_representations_are_recorded() {
        let budget = SizeBudget::default().bytes();
        let descriptors: Vec<Descriptor> = (0..=MAX_REPRESENTATIONS)
            .map(|index| sized(0x2000 + index as u32, "Custom", 4))
            .collect();
        let blocks: Vec<(u32, Arc<[u8]>)> = (0..=MAX_REPRESENTATIONS)
            .map(|index| (0x2000 + index as u32, Arc::from(vec![index as u8; 4])))
            .collect();

        let (bundle, fingerprint, read_ids) = retain_tracking_reads(&descriptors, &blocks, budget);

        assert_eq!(
            bundle.len(),
            MAX_REPRESENTATIONS,
            "the bundle stops at the representation bound"
        );
        assert_eq!(
            bundle
                .get(MAX_REPRESENTATIONS - 1)
                .map(Representation::format_id),
            Some(0x2000 + MAX_REPRESENTATIONS as u32 - 1),
            "the last recorded representation is the 256th descriptor"
        );
        let dropped_id = 0x2000 + MAX_REPRESENTATIONS as u32;
        assert!(
            !read_ids.contains(&dropped_id),
            "the 257th descriptor is never read"
        );

        let mut changed = blocks.clone();
        changed[MAX_REPRESENTATIONS].1 = Arc::from(&b"\xFF\xFF\xFF\xFF"[..]);
        let (_, changed_fingerprint, _) = retain_tracking_reads(&descriptors, &changed, budget);
        assert!(
            fingerprint == changed_fingerprint,
            "the 257th descriptor's differing bytes do not change the fingerprint"
        );
    }

    #[test]
    fn a_block_above_the_read_ceiling_is_not_read() {
        let id = 0xC000;
        let reported = READ_CEILING + 1;
        let (bundle, _, read_ids) = retain_tracking_reads(
            &[sized(id, "PNG", reported)],
            &[(id, Arc::from(&b"\x89PNG"[..]))],
            SizeBudget::default().bytes(),
        );

        assert!(
            read_ids.is_empty(),
            "a block above the read ceiling is never read"
        );
        assert_eq!(
            recorded(&bundle, id).size(),
            Some(reported),
            "the reported size is recorded"
        );
        assert!(
            kept_block(&bundle, id).is_none(),
            "an unread block records no bytes"
        );
    }

    #[test]
    fn an_unknown_size_descriptor_is_not_read() {
        let id = 0xC000;
        let (bundle, _, read_ids) = retain_tracking_reads(
            &[with_state(id, "PNG", SizeState::Unknown)],
            &[(id, Arc::from(&b"\x89PNG"[..]))],
            SizeBudget::default().bytes(),
        );

        assert!(
            read_ids.is_empty(),
            "a descriptor with an unknown size is never read"
        );
        assert_eq!(
            recorded(&bundle, id).size(),
            None,
            "no size is recorded when the platform reports none"
        );
        assert!(
            kept_block(&bundle, id).is_none(),
            "an unread block records no bytes"
        );
    }

    #[test]
    fn a_zero_length_block_is_not_read() {
        let id = 0xC000;
        let (bundle, _, read_ids) = retain_tracking_reads(
            &[with_state(id, "PNG", SizeState::Zero)],
            &[(id, Arc::from(&b""[..]))],
            SizeBudget::default().bytes(),
        );

        assert!(read_ids.is_empty(), "a zero-length block is never read");
        assert_eq!(
            recorded(&bundle, id).size(),
            Some(0),
            "it reports its zero size"
        );
        assert!(
            kept_block(&bundle, id).is_none(),
            "it records no bytes, so no empty block is ever stored"
        );
    }

    #[test]
    fn a_zero_length_block_fingerprints_differently_from_an_unknown_size() {
        let id = 0xC000;
        let budget = SizeBudget::default().bytes();
        let (zero_bundle, zero_fingerprint, zero_reads) = retain_tracking_reads(
            &[with_state(id, "PNG", SizeState::Zero)],
            &[(id, Arc::from(&b""[..]))],
            budget,
        );
        let (unknown_bundle, unknown_fingerprint, unknown_reads) = retain_tracking_reads(
            &[with_state(id, "PNG", SizeState::Unknown)],
            &[(id, Arc::from(&b""[..]))],
            budget,
        );

        assert!(zero_reads.is_empty(), "the zero block is never read");
        assert!(unknown_reads.is_empty(), "the unknown block is never read");
        assert_eq!(recorded(&zero_bundle, id).size(), Some(0));
        assert_eq!(recorded(&unknown_bundle, id).size(), None);
        assert!(
            zero_fingerprint != unknown_fingerprint,
            "a known zero size folds into the fingerprint, unlike an unknown size"
        );
    }

    #[test]
    fn read_receives_the_probed_descriptor() {
        let probed = with_state(0xC000, "PNG", SizeState::Known(4));
        let mut source = fake_source(
            vec![probed.clone()],
            vec![(0xC000, Arc::from(&b"\x89PNG"[..]))],
        );
        let captured =
            capture_from(&mut source, &FakeDecoder, SizeBudget::default()).expect("a capture");

        assert_eq!(
            source.read_descriptors,
            vec![probed],
            "the read receives the already-probed descriptor"
        );
        assert_eq!(kept_block(captured.bundle(), 0xC000), Some(&b"\x89PNG"[..]));
    }

    #[test]
    fn the_read_ceiling_is_inclusive() {
        let id = 0xC000;
        let (_, _, read_ids) = retain_tracking_reads(
            &[sized(id, "PNG", READ_CEILING)],
            &[(id, Arc::from(&b"\x89PNG"[..]))],
            SizeBudget::default().bytes(),
        );

        assert_eq!(
            read_ids,
            [id],
            "a block exactly at the read ceiling is read"
        );
    }

    #[test]
    fn a_denied_handle_format_has_no_size_and_no_bytes() {
        let bitmap = CF_BITMAP;
        let (bundle, _, read_ids) = retain_tracking_reads(
            &[descriptor(bitmap)],
            &[(bitmap, Arc::from(&b"\x01\x02"[..]))],
            SizeBudget::default().bytes(),
        );

        assert!(read_ids.is_empty(), "a denied handle format is never read");
        assert_eq!(
            recorded(&bundle, bitmap).label(),
            "CF_BITMAP",
            "the label is kept"
        );
        assert_eq!(
            recorded(&bundle, bitmap).size(),
            None,
            "a handle has no reported size"
        );
        assert!(
            kept_block(&bundle, bitmap).is_none(),
            "a denied handle records no bytes"
        );
    }

    #[test]
    fn a_denied_handle_records_no_size_even_when_one_is_reported() {
        let budget = SizeBudget::default().bytes();
        let with_size = Descriptor {
            id: CF_BITMAP,
            name: None,
            size: SizeState::Known(4_096),
        };

        let (bundle, sized_fingerprint, read_ids) =
            retain_tracking_reads(std::slice::from_ref(&with_size), &[], budget);
        assert!(
            read_ids.is_empty(),
            "a denied handle is not read even when it reports a size"
        );
        assert_eq!(
            recorded(&bundle, CF_BITMAP).size(),
            None,
            "a denied handle records no size, whatever the platform reported"
        );

        let (plain_bundle, plain_fingerprint, _) =
            retain_tracking_reads(&[descriptor(CF_BITMAP)], &[], budget);
        assert_eq!(
            bundle, plain_bundle,
            "a reported size never enters a denied handle's inventory"
        );
        assert!(
            sized_fingerprint == plain_fingerprint,
            "a denied handle folds as unread with no size"
        );
    }

    #[test]
    fn the_fingerprint_does_not_depend_on_the_budget() {
        let one_mib = 1024 * 1024;
        let text = CF_UNICODETEXT;
        let png = 0xC000;
        let descriptors = [
            sized(text, "CF_UNICODETEXT", (one_mib + 1) as u64),
            sized(png, "PNG", 4),
        ];
        let blocks = [
            (text, Arc::from(vec![7u8; one_mib + 1])),
            (png, Arc::from(&b"\x89PNG"[..])),
        ];

        let (small_bundle, small_fingerprint) = retain(&descriptors, &blocks, one_mib as u64);
        let (large_bundle, large_fingerprint) =
            retain(&descriptors, &blocks, SizeBudget::default().bytes());

        assert!(
            kept_block(&small_bundle, text).is_none(),
            "the 1 MiB budget drops the oversized block"
        );
        assert_eq!(
            kept_block(&large_bundle, text).map(<[u8]>::len),
            Some(one_mib + 1),
            "the default budget retains it"
        );
        assert!(
            small_fingerprint == large_fingerprint,
            "the same blocks hash the same under any budget"
        );
    }

    #[test]
    fn the_fingerprint_covers_a_block_that_is_not_retained() {
        let one_mib = 1024 * 1024;
        let filler = 0xC000;
        let tail = 0xC001;
        let descriptors = [
            sized(filler, "Filler", one_mib as u64),
            sized(tail, "Tail", 4),
        ];

        let (first_bundle, first_fingerprint) = retain(
            &descriptors,
            &[
                (filler, Arc::from(vec![0u8; one_mib])),
                (tail, Arc::from(&b"\xAA\xAA\xAA\xAA"[..])),
            ],
            one_mib as u64,
        );
        let (second_bundle, second_fingerprint) = retain(
            &descriptors,
            &[
                (filler, Arc::from(vec![0u8; one_mib])),
                (tail, Arc::from(&b"\xBB\xBB\xBB\xBB"[..])),
            ],
            one_mib as u64,
        );

        assert!(
            kept_block(&first_bundle, tail).is_none() && kept_block(&second_bundle, tail).is_none(),
            "the entry cap drops the tail block in both captures"
        );
        assert!(
            first_fingerprint != second_fingerprint,
            "a differing non-retained block still changes the fingerprint"
        );
    }

    #[test]
    fn a_block_above_the_ceiling_is_fingerprinted_by_id_and_size() {
        let budget = SizeBudget::default().bytes();
        let over_ceiling = READ_CEILING + 1;
        let id = 0xC000;
        let same = retain(&[sized(id, "PNG", over_ceiling)], &[], budget).1;
        let same_again = retain(&[sized(id, "PNG", over_ceiling)], &[], budget).1;
        assert!(
            same == same_again,
            "two unread blocks with the same id and size match"
        );

        let different_id = retain(&[sized(0xC001, "PNG", over_ceiling)], &[], budget).1;
        assert!(same != different_id, "a different id differs");

        let different_size = retain(&[sized(id, "PNG", over_ceiling + 1)], &[], budget).1;
        assert!(same != different_size, "a different size differs");
    }

    #[test]
    fn a_refused_read_is_folded_as_unread_with_its_size() {
        let id = 0xC000;
        let mut source = fake_source(
            vec![sized(id, "PNG", 4)],
            vec![(id, Arc::from(&b"\x89PNG"[..]))],
        );
        source.refused = vec![id];

        let (bundle, _, read_ids) = retain_source(&mut source, SizeBudget::default().bytes());

        assert_eq!(read_ids, [id], "the descriptor qualifies for reading");
        assert!(
            kept_block(&bundle, id).is_none(),
            "a refused read records no bytes"
        );
        assert_eq!(
            recorded(&bundle, id).size(),
            Some(4),
            "a refused read keeps its reported size"
        );
    }

    #[test]
    fn capture_reads_each_allowed_block_once_in_recorded_order() {
        let file_block = wide_dropfiles(&["C:\\one.txt"]);
        let image_block = png(16, 9);
        let text_block = utf16("hello");
        let ansi_block: Arc<[u8]> = Arc::from(&b"ansi"[..]);
        let oem_block: Arc<[u8]> = Arc::from(&b"oem"[..]);
        let html_block: Arc<[u8]> = Arc::from(&b"<p>hi</p>"[..]);
        let marker_block: Arc<[u8]> = Arc::from(&b"marker"[..]);
        let denied_block: Arc<[u8]> = Arc::from(&b"denied"[..]);
        let unknown_block: Arc<[u8]> = Arc::from(&b"unknown"[..]);
        let zero_block: Arc<[u8]> = Arc::from(&b"zero"[..]);
        let over_ceiling_block: Arc<[u8]> = Arc::from(&b"over ceiling"[..]);
        let descriptors = vec![
            sized(CF_HDROP, "CF_HDROP", file_block.len() as u64),
            sized(0xC000, "PNG", image_block.len() as u64),
            sized(CF_UNICODETEXT, "CF_UNICODETEXT", text_block.len() as u64),
            sized(CF_TEXT, "CF_TEXT", ansi_block.len() as u64),
            sized(CF_OEMTEXT, "CF_OEMTEXT", oem_block.len() as u64),
            sized(0xC001, "HTML Format", html_block.len() as u64),
            sized(0xC002, "Clipboard Viewer Ignore", marker_block.len() as u64),
            Descriptor {
                id: CF_BITMAP,
                name: Some("CF_BITMAP".to_owned()),
                size: SizeState::Known(denied_block.len() as u64),
            },
            with_state(0xC003, "PNG", SizeState::Unknown),
            with_state(CF_LOCALE, "CF_LOCALE", SizeState::Zero),
            sized(0xC004, "PNG", READ_CEILING + 1),
        ];
        let blocks = vec![
            (CF_HDROP, Arc::clone(&file_block)),
            (0xC000, Arc::clone(&image_block)),
            (CF_UNICODETEXT, Arc::clone(&text_block)),
            (CF_TEXT, Arc::clone(&ansi_block)),
            (CF_OEMTEXT, Arc::clone(&oem_block)),
            (0xC001, Arc::clone(&html_block)),
            (0xC002, Arc::clone(&marker_block)),
            (CF_BITMAP, Arc::clone(&denied_block)),
            (0xC003, Arc::clone(&unknown_block)),
            (CF_LOCALE, Arc::clone(&zero_block)),
            (0xC004, Arc::clone(&over_ceiling_block)),
        ];
        let mut source = fake_source(descriptors, blocks);

        let captured =
            capture_from(&mut source, &FakeDecoder, SizeBudget::default()).expect("a file capture");

        assert_eq!(
            source.read_ids,
            [
                CF_HDROP,
                0xC000,
                CF_UNICODETEXT,
                CF_TEXT,
                CF_OEMTEXT,
                0xC001,
                0xC002
            ],
            "every allowed block is read once in recorded order, and unreadable blocks are never read"
        );
        assert_eq!(captured.display_text(), "\u{f4a5} File:\nC:\\one.txt");
        assert_eq!(captured.kind(), rappel_core::Kind::Files);
        assert_eq!(captured.file_count(), Some(1));
    }

    #[test]
    fn capture_preserves_recorded_retention_order_and_display_precedence() {
        let text_block = utf16("ab");
        let image_block = dib(10, 20);
        let file_block = ansi_dropfiles(&["C:\\a"]);
        let block_len = |block: &Arc<[u8]>| block.len() as u64;
        let descriptors = vec![
            sized(CF_UNICODETEXT, "CF_UNICODETEXT", block_len(&text_block)),
            sized(CF_DIB, "CF_DIB", block_len(&image_block)),
            sized(CF_HDROP, "CF_HDROP", block_len(&file_block)),
        ];
        let blocks = vec![
            (CF_UNICODETEXT, Arc::clone(&text_block)),
            (CF_DIB, Arc::clone(&image_block)),
            (CF_HDROP, Arc::clone(&file_block)),
        ];
        let mut source = fake_source(descriptors, blocks);

        let captured =
            capture_from(&mut source, &FakeDecoder, SizeBudget::new(30)).expect("a file capture");

        let recorded_ids: Vec<u32> = captured
            .bundle()
            .iter()
            .map(Representation::format_id)
            .collect();
        assert_eq!(
            recorded_ids,
            [CF_UNICODETEXT, CF_DIB, CF_HDROP],
            "the bundle keeps recorded enumeration order"
        );
        assert!(
            recorded(captured.bundle(), CF_UNICODETEXT).is_retained(),
            "the first block fits the budget"
        );
        assert!(
            recorded(captured.bundle(), CF_DIB).is_retained(),
            "the second block fits the remaining budget"
        );
        assert!(
            !recorded(captured.bundle(), CF_HDROP).is_retained(),
            "the third block is dropped by the cap in recorded order"
        );
        assert_eq!(
            captured.display_text(),
            "\u{f4a5} File:\nC:\\a",
            "the dropped file list still wins the file-list branch"
        );
        assert_eq!(captured.kind(), rappel_core::Kind::Files);
        assert_eq!(captured.file_count(), Some(1));
    }

    #[test]
    fn an_unretained_display_block_is_dropped_before_the_next_read() {
        let dropped_text = "dropped display text";
        let dropped_block = utf16(dropped_text);
        let retained_block: Arc<[u8]> = Arc::from(&b"kept"[..]);
        let watched = Arc::downgrade(&dropped_block);
        let dropped_len = dropped_block.len() as u64;
        let retained_len = retained_block.len() as u64;
        let mut blocks = BTreeMap::new();
        blocks.insert(CF_UNICODETEXT, dropped_block);
        blocks.insert(CF_TEXT, Arc::clone(&retained_block));
        let mut source = ReleasingSource {
            descriptors: vec![
                sized(CF_UNICODETEXT, "CF_UNICODETEXT", dropped_len),
                sized(CF_TEXT, "CF_TEXT", retained_len),
            ],
            blocks,
            watched: Some(watched),
            watched_alive_on_second_read: None,
            read_ids: Vec::new(),
        };

        let captured =
            capture_from(&mut source, &FakeDecoder, SizeBudget::new(8)).expect("a text capture");

        assert_eq!(
            source.read_ids,
            [CF_UNICODETEXT, CF_TEXT],
            "both text blocks are read once in recorded order"
        );
        assert_eq!(
            source.watched_alive_on_second_read,
            Some(false),
            "the dropped block is released before the next block is read"
        );
        assert_eq!(
            captured.display_text(),
            dropped_text,
            "the dropped block still supplies its display fact"
        );
        assert_eq!(captured.kind(), rappel_core::Kind::Text);
        assert!(
            !recorded(captured.bundle(), CF_UNICODETEXT).is_retained(),
            "the dropped text block is not retained"
        );
        assert!(
            recorded(captured.bundle(), CF_TEXT).is_retained(),
            "the later block fits the budget once the dropped block is released"
        );
    }

    #[test]
    fn a_text_copy_is_assembled_as_kind_text() {
        let text = "hello from the clipboard";
        let block = utf16(text);
        let block_len = block.len() as u64;

        let mut source = fake_source(
            vec![sized(CF_UNICODETEXT, "CF_UNICODETEXT", block_len)],
            vec![(CF_UNICODETEXT, Arc::clone(&block))],
        );
        let captured =
            capture_from(&mut source, &FakeDecoder, SizeBudget::default()).expect("a text capture");

        assert_eq!(captured.display_text(), text);
        assert_eq!(captured.kind(), rappel_core::Kind::Text);
        assert_eq!(
            kept_block(captured.bundle(), CF_UNICODETEXT),
            Some(&block[..]),
            "the text block is retained in the bundle"
        );

        let mut same_source = fake_source(
            vec![sized(CF_UNICODETEXT, "CF_UNICODETEXT", block_len)],
            vec![(CF_UNICODETEXT, Arc::clone(&block))],
        );
        let same = capture_from(&mut same_source, &FakeDecoder, SizeBudget::default())
            .expect("a text capture");
        assert!(
            captured.fingerprint() == same.fingerprint(),
            "the same bytes derive the same fingerprint"
        );

        let mut other_source = fake_source(
            vec![sized(CF_UNICODETEXT, "CF_UNICODETEXT", block_len)],
            vec![(CF_UNICODETEXT, utf16("a different clipboard"))],
        );
        let other = capture_from(&mut other_source, &FakeDecoder, SizeBudget::default())
            .expect("a text capture");
        assert!(
            captured.fingerprint() != other.fingerprint(),
            "different bytes derive a different fingerprint"
        );
    }

    #[test]
    fn a_file_copy_is_assembled_as_kind_files() {
        let block = wide_dropfiles(&["C:\\one.txt", "D:\\two.txt"]);
        let block_len = block.len() as u64;
        let mut source = fake_source(
            vec![sized(CF_HDROP, "CF_HDROP", block_len)],
            vec![(CF_HDROP, Arc::clone(&block))],
        );
        let captured =
            capture_from(&mut source, &FakeDecoder, SizeBudget::default()).expect("a file capture");

        assert_eq!(
            captured.display_text(),
            "\u{f4a5} Files:\nC:\\one.txt\nD:\\two.txt"
        );
        assert_eq!(captured.kind(), rappel_core::Kind::Files);
        assert_eq!(captured.file_count(), Some(2));
        assert_eq!(
            kept_block(captured.bundle(), CF_HDROP),
            Some(&block[..]),
            "the file list is retained in the bundle"
        );
    }

    #[test]
    fn an_image_copy_is_assembled_as_kind_image() {
        let block = png(1280, 720);
        let block_len = block.len() as u64;
        let mut source = fake_source(
            vec![sized(0xC000, "PNG", block_len)],
            vec![(0xC000, Arc::clone(&block))],
        );
        let captured = capture_from(&mut source, &FakeDecoder, SizeBudget::default())
            .expect("an image capture");

        assert_eq!(captured.display_text(), "\u{f4e5} Image: 1280×720, PNG");
        assert_eq!(captured.kind(), rappel_core::Kind::Image);
        assert_eq!(
            kept_block(captured.bundle(), 0xC000),
            Some(&block[..]),
            "the image block is retained in the bundle"
        );
    }

    /// The `CF_BITMAP` descriptor: a denied live handle, recorded unread with no
    /// size.
    fn bitmap_descriptor() -> Descriptor {
        named(CF_BITMAP, "CF_BITMAP")
    }

    /// The `CF_DIB` descriptor, reporting the block's length so it is read.
    fn dib_descriptor(block: &[u8]) -> Descriptor {
        sized(CF_DIB, "CF_DIB", block.len() as u64)
    }

    /// An image copy whose `CF_BITMAP` and `CF_DIB` arrive in the given order.
    fn image_copy(descriptors: [Descriptor; 2], block: Arc<[u8]>) -> CapturedContent {
        let mut source = fake_source(descriptors.to_vec(), vec![(CF_DIB, block)]);
        capture_from(&mut source, &FakeDecoder, SizeBudget::default()).expect("an image capture")
    }

    #[test]
    fn swapping_cf_bitmap_and_cf_dib_order_keeps_the_fingerprint_equal() {
        let block = dib(800, 600);
        let bitmap_first = image_copy(
            [bitmap_descriptor(), dib_descriptor(&block)],
            Arc::clone(&block),
        );
        let dib_first = image_copy([dib_descriptor(&block), bitmap_descriptor()], block);

        assert_eq!(bitmap_first.display_text(), dib_first.display_text());
        assert!(
            bitmap_first.fingerprint() == dib_first.fingerprint(),
            "the same formats and bytes are one identity whatever their order"
        );
    }

    #[test]
    fn different_bytes_under_one_format_still_change_the_fingerprint() {
        let first = dib(800, 600);
        let second = dib(800, 601);
        let unchanged = image_copy([bitmap_descriptor(), dib_descriptor(&first)], first);
        let changed = image_copy([bitmap_descriptor(), dib_descriptor(&second)], second);

        assert!(
            unchanged.fingerprint() != changed.fingerprint(),
            "a differing block under the same format is a different identity"
        );
    }

    /// The eight formats of the screenshot pair, in recorded order.
    fn screenshot_descriptors() -> Vec<Descriptor> {
        vec![
            sized(0xC000, "DataObject", 8),
            named(CF_BITMAP, "CF_BITMAP"),
            sized(0xC001, "PNG", 959),
            sized(0xC002, "CanUploadToCloudClipboard", 4),
            sized(0xC003, "CanIncludeInClipboardHistory", 4),
            sized(0xC004, "Ole Private Data", 312),
            sized(CF_DIB, "CF_DIB", 20_380),
            sized(CF_DIBV5, "CF_DIBV5", 20_464),
        ]
    }

    /// One copy of the screenshot pair: every block identical except the
    /// eight-byte `DataObject` reference.
    fn screenshot_copy(data_object: [u8; 8]) -> CapturedContent {
        let blocks = vec![
            (0xC000, Arc::from(&data_object[..])),
            (0xC001, Arc::from(vec![0x89u8; 959])),
            (0xC002, Arc::from(&[0x01, 0x02, 0x03, 0x04][..])),
            (0xC003, Arc::from(&[0x05, 0x06, 0x07, 0x08][..])),
            (0xC004, Arc::from(vec![0x11u8; 312])),
            (CF_DIB, Arc::from(vec![0x21u8; 20_380])),
            (CF_DIBV5, Arc::from(vec![0x31u8; 20_464])),
        ];
        let mut source = fake_source(screenshot_descriptors(), blocks);
        capture_from(&mut source, &FakeDecoder, SizeBudget::default())
            .expect("a screenshot capture")
    }

    #[test]
    fn the_screenshot_pair_differs_only_in_dataobject_and_fingerprints_equally() {
        let first = screenshot_copy([0x12, 0x0b, 0x42, 0x60, 0x64, 0xa4, 0x19, 0xdb]);
        let second = screenshot_copy([0xbd, 0x60, 0xac, 0xb6, 0x58, 0xc7, 0x9e, 0x45]);

        assert_eq!(first.display_text(), second.display_text());
        let data_object = recorded(first.bundle(), 0xC000);
        assert_eq!(data_object.role(), FormatRole::Content);
        assert!(data_object.is_process_local_reference());
        assert!(data_object.is_retained());
        assert_eq!(
            first.fingerprint(),
            second.fingerprint(),
            "the process-local DataObject reference does not identify the screenshot"
        );
    }

    #[test]
    fn content_fingerprints_ignore_a_side_dataobject_reference() {
        let capture = |reference: [u8; 8]| {
            let text = utf16("same text");
            let mut source = fake_source(
                vec![
                    sized(CF_UNICODETEXT, "CF_UNICODETEXT", text.len() as u64),
                    sized(0xC000, "DataObject", reference.len() as u64),
                ],
                vec![(CF_UNICODETEXT, text), (0xC000, Arc::from(&reference[..]))],
            );
            capture_from(&mut source, &FakeDecoder, SizeBudget::default()).expect("a text capture")
        };
        let first = capture([1, 2, 3, 4, 5, 6, 7, 8]);
        let second = capture([8, 7, 6, 5, 4, 3, 2, 1]);

        assert_eq!(first.fingerprint(), second.fingerprint());
        assert!(recorded(first.bundle(), 0xC000).is_process_local_reference());
        assert!(recorded(first.bundle(), CF_UNICODETEXT).is_retained());
    }

    #[test]
    fn two_dataobject_only_copies_with_different_bytes_fingerprint_differently() {
        let capture = |bytes: [u8; 8]| {
            let mut source = fake_source(
                vec![sized(0xC000, "DataObject", 8)],
                vec![(0xC000, Arc::from(&bytes[..]))],
            );
            capture_from(&mut source, &FakeDecoder, SizeBudget::default())
                .expect("a DataObject capture")
        };
        let first = capture([1, 2, 3, 4, 5, 6, 7, 8]);
        let second = capture([8, 7, 6, 5, 4, 3, 2, 1]);

        assert_ne!(
            first.fingerprint(),
            second.fingerprint(),
            "a DataObject-only copy still has a meaningful identity"
        );
    }

    #[test]
    fn a_dataobject_representation_stays_in_the_bundle_and_the_restore_plan() {
        let data_object = [1u8, 2, 3, 4, 5, 6, 7, 8];
        let content = captured(
            "Image: PNG",
            Kind::Image,
            &[
                (0xC000, "PNG", Some(&b"png"[..])),
                (0xC001, "DataObject", Some(&data_object[..])),
            ],
        );

        let bundle = content.bundle();
        let recorded_ids: Vec<u32> = bundle.iter().map(Representation::format_id).collect();
        assert_eq!(recorded_ids, [0xC000, 0xC001]);
        assert_eq!(recorded(bundle, 0xC001).label(), "DataObject");
        assert_eq!(recorded(bundle, 0xC001).size(), Some(8));
        assert_eq!(recorded(bundle, 0xC001).role(), FormatRole::Content);
        assert!(recorded(bundle, 0xC001).is_process_local_reference());
        assert!(recorded(bundle, 0xC001).is_retained());
        assert_eq!(
            restore_plan(&content),
            vec![set(0xC000, b"png"), set(0xC001, &data_object)]
        );
    }

    #[test]
    fn capturing_the_second_screenshot_copy_drops_it_against_the_head() {
        let first = screenshot_copy([0x12, 0x0b, 0x42, 0x60, 0x64, 0xa4, 0x19, 0xdb]);
        let second = screenshot_copy([0xbd, 0x60, 0xac, 0xb6, 0x58, 0xc7, 0x9e, 0x45]);
        let mut picker = Picker::new(&Settings::default());

        picker.capture(Capture::from_content(
            first,
            RecencyTime::new(Duration::from_secs(1)),
        ));
        picker.capture(Capture::from_content(
            second,
            RecencyTime::new(Duration::from_secs(2)),
        ));

        assert_eq!(
            picker.result_count(),
            1,
            "History keeps one Entry for the duplicated screenshot"
        );
    }

    #[test]
    fn swapping_the_formats_keeps_each_bundle_in_its_recorded_order() {
        let block = dib(800, 600);
        let bitmap_first = image_copy(
            [bitmap_descriptor(), dib_descriptor(&block)],
            Arc::clone(&block),
        );
        let dib_first = image_copy([dib_descriptor(&block), bitmap_descriptor()], block);
        let recorded_ids = |content: &CapturedContent| -> Vec<u32> {
            content
                .bundle()
                .iter()
                .map(Representation::format_id)
                .collect()
        };

        assert_eq!(recorded_ids(&bitmap_first), [CF_BITMAP, CF_DIB]);
        assert_eq!(recorded_ids(&dib_first), [CF_DIB, CF_BITMAP]);
    }

    #[test]
    fn an_html_only_capture_is_assembled_as_kind_rich_text() {
        let mut source = fake_source(vec![named(0xC000, "HTML Format")], vec![]);
        let captured = capture_from(&mut source, &FakeDecoder, SizeBudget::default())
            .expect("a rich text capture");

        assert_eq!(captured.display_text(), "HTML Format");
        assert_eq!(captured.kind(), rappel_core::Kind::RichText);
        assert_eq!(captured.format_count(), 1);
    }

    #[test]
    fn a_marker_only_capture_is_a_view_only_kind_other() {
        let mut source = fake_source(vec![named(0xC000, "Clipboard Viewer Ignore")], vec![]);
        let captured = capture_from(&mut source, &FakeDecoder, SizeBudget::default())
            .expect("a marker capture");

        assert_eq!(captured.kind(), rappel_core::Kind::Other);
        assert_eq!(captured.display_text(), "Clipboard Viewer Ignore");
        assert!(
            !captured.display_text().is_empty(),
            "markers are content enough to store"
        );
        assert!(
            !captured.is_restorable(),
            "markers never make an entry restorable on their own"
        );
    }

    #[test]
    fn a_context_only_capture_is_a_view_only_kind_other() {
        let mut source = fake_source(vec![descriptor(CF_LOCALE)], vec![]);
        let captured = capture_from(&mut source, &FakeDecoder, SizeBudget::default())
            .expect("a context capture");

        assert_eq!(captured.kind(), rappel_core::Kind::Other);
        assert_eq!(captured.display_text(), "CF_LOCALE");
        assert!(
            !captured.is_restorable(),
            "context never makes an entry restorable on its own"
        );
    }

    #[test]
    fn a_denied_only_capture_is_a_view_only_kind_other() {
        let mut source = fake_source(vec![descriptor(CF_BITMAP)], vec![]);
        let captured = capture_from(&mut source, &FakeDecoder, SizeBudget::default())
            .expect("a denied capture");

        assert_eq!(captured.kind(), rappel_core::Kind::Other);
        assert_eq!(captured.display_text(), "CF_BITMAP");
        assert_eq!(
            recorded(captured.bundle(), CF_BITMAP).role(),
            FormatRole::Denied
        );
        assert!(
            !captured.is_restorable(),
            "denied handles never make an entry restorable on their own"
        );
    }

    #[test]
    fn marker_named_formats_never_supply_image_text_or_file_branches() {
        let marker_name = "Clipboard Viewer Ignore";

        let image_block = png(16, 9);
        let mut image_source = fake_source(
            vec![sized(0xC000, marker_name, image_block.len() as u64)],
            vec![(0xC000, image_block)],
        );
        let image_capture = capture_from(&mut image_source, &FakeDecoder, SizeBudget::default())
            .expect("a marker capture");
        assert_eq!(image_capture.kind(), rappel_core::Kind::Other);
        assert_eq!(image_capture.display_text(), marker_name);
        assert_eq!(
            recorded(image_capture.bundle(), 0xC000).role(),
            FormatRole::Marker
        );
        assert!(!image_capture.is_restorable());

        let text_block = utf16("hidden text");
        let mut text_source = fake_source(
            vec![sized(CF_UNICODETEXT, marker_name, text_block.len() as u64)],
            vec![(CF_UNICODETEXT, text_block)],
        );
        let text_capture = capture_from(&mut text_source, &FakeDecoder, SizeBudget::default())
            .expect("a marker capture");
        assert_eq!(text_capture.kind(), rappel_core::Kind::Other);
        assert_eq!(text_capture.display_text(), marker_name);
        assert_eq!(
            recorded(text_capture.bundle(), CF_UNICODETEXT).role(),
            FormatRole::Marker
        );
        assert!(!text_capture.is_restorable());

        let file_block = ansi_dropfiles(&["C:\\hidden.txt"]);
        let mut file_source = fake_source(
            vec![sized(CF_HDROP, marker_name, file_block.len() as u64)],
            vec![(CF_HDROP, file_block)],
        );
        let file_capture = capture_from(&mut file_source, &FakeDecoder, SizeBudget::default())
            .expect("a marker capture");
        assert_eq!(file_capture.kind(), rappel_core::Kind::Other);
        assert_eq!(file_capture.display_text(), marker_name);
        assert_eq!(file_capture.file_count(), None);
        assert_eq!(
            recorded(file_capture.bundle(), CF_HDROP).role(),
            FormatRole::Marker
        );
        assert!(!file_capture.is_restorable());
    }

    #[test]
    fn an_empty_copy_is_not_captured() {
        let mut source = fake_source(vec![], vec![]);

        assert!(
            capture_from(&mut source, &FakeDecoder, SizeBudget::default()).is_none(),
            "no representations and no display text is not a capture"
        );
    }

    #[test]
    fn a_whitespace_only_text_copy_is_stored_as_kind_text() {
        let text = "  \t\r\n";
        let block = utf16(text);
        let block_len = block.len() as u64;
        let mut source = fake_source(
            vec![sized(CF_UNICODETEXT, "CF_UNICODETEXT", block_len)],
            vec![(CF_UNICODETEXT, Arc::clone(&block))],
        );
        let captured = capture_from(&mut source, &FakeDecoder, SizeBudget::default())
            .expect("a whitespace text capture");

        assert_eq!(captured.display_text(), text);
        assert_eq!(captured.kind(), rappel_core::Kind::Text);
        assert_eq!(
            kept_block(captured.bundle(), CF_UNICODETEXT),
            Some(&block[..])
        );
    }

    #[test]
    fn a_file_list_over_the_retention_cap_still_supplies_its_paths_and_count() {
        let one_mib = 1024 * 1024;
        let mut block = wide_dropfiles(&["C:\\one.txt", "D:\\two.txt"]).to_vec();
        let padding = one_mib;
        let offset = DROPFILES_HEADER_SIZE + padding;
        block[0..4].copy_from_slice(&(offset as u32).to_le_bytes());
        block.splice(
            DROPFILES_HEADER_SIZE..DROPFILES_HEADER_SIZE,
            vec![0u8; padding],
        );
        let block: Arc<[u8]> = Arc::from(block);
        let block_len = block.len() as u64;

        let mut source = fake_source(
            vec![sized(CF_HDROP, "CF_HDROP", block_len)],
            vec![(CF_HDROP, block)],
        );
        let captured = capture_from(&mut source, &FakeDecoder, SizeBudget::new(one_mib as u64))
            .expect("an over-cap file capture");

        assert!(
            !recorded(captured.bundle(), CF_HDROP).is_retained(),
            "a file list over the retention cap is not retained"
        );
        assert_eq!(
            recorded(captured.bundle(), CF_HDROP).size(),
            Some(block_len),
            "the dropped file list keeps its reported size"
        );
        assert_eq!(
            captured.display_text(),
            "\u{f4a5} Files:\nC:\\one.txt\nD:\\two.txt"
        );
        assert_eq!(captured.kind(), rappel_core::Kind::Files);
        assert_eq!(captured.file_count(), Some(2));
    }

    #[test]
    fn a_text_block_over_the_retention_cap_keeps_its_full_display_text() {
        let one_mib = 1024 * 1024;
        let text = "x".repeat(one_mib);
        let block = utf16(&text);
        let block_len = block.len() as u64;

        let mut source = fake_source(
            vec![sized(CF_UNICODETEXT, "CF_UNICODETEXT", block_len)],
            vec![(CF_UNICODETEXT, block)],
        );
        let captured = capture_from(&mut source, &FakeDecoder, SizeBudget::new(one_mib as u64))
            .expect("an over-cap text capture");

        assert_eq!(captured.display_text(), text);
        assert_eq!(captured.kind(), rappel_core::Kind::Text);
        assert!(
            captured.is_restorable(),
            "a kind text entry is restorable through its display text"
        );
        assert!(
            !recorded(captured.bundle(), CF_UNICODETEXT).is_retained(),
            "the text block over the retention cap records no bytes"
        );
    }

    #[test]
    fn a_block_above_the_read_ceiling_supplies_no_content() {
        let reported = READ_CEILING + 1;
        let block = utf16("must not appear");
        let mut source = fake_source(
            vec![sized(CF_UNICODETEXT, "CF_UNICODETEXT", reported)],
            vec![(CF_UNICODETEXT, block)],
        );
        let captured = capture_from(&mut source, &FakeDecoder, SizeBudget::default())
            .expect("an unread format is a capture");

        assert!(
            kept_block(captured.bundle(), CF_UNICODETEXT).is_none(),
            "a block above the read ceiling records no bytes"
        );
        assert_eq!(
            recorded(captured.bundle(), CF_UNICODETEXT).size(),
            Some(reported),
            "the reported size is still recorded"
        );
        assert_eq!(
            captured.display_text(),
            "CF_UNICODETEXT",
            "the over-ceiling block supplies no display text"
        );
        assert_eq!(captured.kind(), rappel_core::Kind::Other);
        assert!(
            !captured.is_restorable(),
            "an unread block alone makes a view-only entry"
        );
    }

    #[test]
    fn the_two_hundred_and_fifty_seventh_format_is_dropped_entirely() {
        let first = 0x3000;
        let dropped = first + MAX_REPRESENTATIONS as u32;
        let descriptors: Vec<Descriptor> = (0..MAX_REPRESENTATIONS)
            .map(|index| sized(first + index as u32, "Custom", 4))
            .chain(std::iter::once(sized(dropped, "HTML Format", 4)))
            .collect();
        let blocks: Vec<(u32, Arc<[u8]>)> = (0..=MAX_REPRESENTATIONS)
            .map(|index| {
                let id = first + index as u32;
                (id, Arc::from(vec![index as u8; 4]))
            })
            .collect();
        let mut source = fake_source(descriptors, blocks);
        let captured = capture_from(&mut source, &FakeDecoder, SizeBudget::default())
            .expect("a many-format capture");

        assert_eq!(captured.format_count(), MAX_REPRESENTATIONS);
        assert_eq!(
            source.read_ids.len(),
            MAX_REPRESENTATIONS,
            "only the first 256 descriptors are read"
        );
        assert!(
            !source.read_ids.contains(&dropped),
            "the 257th descriptor is never read"
        );
        assert!(
            captured
                .bundle()
                .iter()
                .all(|representation| representation.format_id() != dropped),
            "the 257th descriptor records no representation"
        );
        assert_eq!(
            captured.display_text(),
            "Custom",
            "the 257th descriptor does not influence the display text"
        );
        assert_eq!(captured.kind(), rappel_core::Kind::Other);
    }

    #[test]
    fn retained_bytes_are_the_source_arc_not_a_copy() {
        let block: Arc<[u8]> = Arc::from(&b"shared payload"[..]);
        let mut source = fake_source(
            vec![sized(CF_TEXT, "CF_TEXT", block.len() as u64)],
            vec![(CF_TEXT, Arc::clone(&block))],
        );
        let (bundle, _, _) = retain_source(&mut source, SizeBudget::default().bytes());

        let retained = recorded(&bundle, CF_TEXT).bytes().expect("retained bytes");
        assert!(
            Arc::ptr_eq(retained, &block),
            "the retained bytes share the source allocation instead of copying it"
        );
    }
}
