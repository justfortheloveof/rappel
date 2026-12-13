//! Platform-independent capture policy for the Windows shell.
//!
//! The OS layer enumerates clipboard formats and supplies their blocks; this
//! module decides what each one is and what it is called. It is unit-tested on
//! Linux and has no `windows` imports (no `windows-sys`, no `clipboard-win`).

// The capture assembly and the Win32 source adapter are this module's callers;
// the policy is pinned here before them.
#![allow(dead_code)]

use std::sync::Arc;

/// The most Rappel ever reads from one Representation.
///
/// The retention caps and the adapter's read guard both derive from it.
pub(crate) const READ_CEILING: u64 = 128 * 1024 * 1024;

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

/// One enumerated clipboard format: its native id, the registered name when the
/// platform has one, and the reported byte length when the platform has one.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct Descriptor {
    pub(crate) id: u32,
    pub(crate) name: Option<String>,
    pub(crate) size: Option<u64>,
}

/// What one clipboard format means for capture.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum FormatClass {
    /// Retained and restored byte-for-byte.
    Content,
    /// A sensitivity marker: stored like any other format, never restorable alone.
    Marker,
    /// Context such as `CF_LOCALE`: recorded for fidelity, never restorable alone.
    Context,
    /// A live handle that must never be restored verbatim.
    Denied,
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
    /// The policy only calls this for a descriptor whose size is known and at
    /// or below [`READ_CEILING`], so it needs no separate "present but empty"
    /// outcome.
    fn read(&mut self, id: u32) -> Option<Arc<[u8]>>;

    /// The clipboard sequence number, sampled while the same observation is
    /// still open.
    ///
    /// It belongs to the port because it is part of one clipboard observation,
    /// not a separate global read.
    fn sequence(&mut self) -> Option<u32>;
}

impl Descriptor {
    /// Classifies the format.
    pub(crate) fn class(&self) -> FormatClass {
        if Self::is_denied_handle(self.id) {
            return FormatClass::Denied;
        }
        if self.is_marker() {
            return FormatClass::Marker;
        }
        if self.id == CF_LOCALE {
            return FormatClass::Context;
        }
        FormatClass::Content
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

    /// Formats that carry a live handle and must never be restored verbatim.
    fn is_denied_handle(id: u32) -> bool {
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
}

#[cfg(test)]
mod tests {
    use super::*;

    fn descriptor(id: u32) -> Descriptor {
        Descriptor {
            id,
            name: None,
            size: None,
        }
    }

    fn named(id: u32, name: &str) -> Descriptor {
        Descriptor {
            id,
            name: Some(name.to_owned()),
            size: None,
        }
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
            assert_eq!(descriptor(id).class(), FormatClass::Denied, "id {id:#06X}");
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
            assert_eq!(descriptor(id).class(), FormatClass::Denied, "id {id:#06X}");
        }
    }

    #[test]
    fn gdi_object_range_is_denied_at_both_ends_and_not_beyond() {
        assert_eq!(descriptor(CF_GDIOBJFIRST).class(), FormatClass::Denied);
        assert_eq!(descriptor(CF_GDIOBJLAST).class(), FormatClass::Denied);
        assert_eq!(descriptor(CF_GDIOBJFIRST - 1).class(), FormatClass::Content);
        assert_eq!(descriptor(CF_GDIOBJLAST + 1).class(), FormatClass::Content);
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
                named(0xC000, name).class(),
                FormatClass::Marker,
                "name {name}"
            );
        }
    }

    #[test]
    fn a_non_marker_registered_name_stays_content() {
        assert_eq!(named(0xC001, "PNG").class(), FormatClass::Content);
        assert_eq!(named(0xC002, "image/png").class(), FormatClass::Content);
    }

    #[test]
    fn locale_is_context_not_marker_and_not_content() {
        assert_eq!(descriptor(CF_LOCALE).class(), FormatClass::Context);
    }

    #[test]
    fn an_id_next_to_a_denied_handle_stays_content() {
        assert_eq!(
            descriptor(CF_OWNERDISPLAY - 1).class(),
            FormatClass::Content
        );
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
        sequence: Option<u32>,
    }

    impl ClipboardSource for FakeSource {
        fn descriptors(&mut self) -> Vec<Descriptor> {
            self.descriptors.clone()
        }

        fn read(&mut self, id: u32) -> Option<Arc<[u8]>> {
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

    #[test]
    fn a_fake_source_supplies_canned_blocks_sequence_and_refusals() {
        let block: Arc<[u8]> = Arc::from(&b"\x01\x02"[..]);
        let mut source = FakeSource {
            descriptors: vec![descriptor(CF_TEXT), descriptor(CF_DIB)],
            blocks: vec![(CF_TEXT, Arc::clone(&block))],
            refused: vec![CF_DIB],
            sequence: Some(42),
        };

        assert_eq!(
            source.descriptors(),
            vec![descriptor(CF_TEXT), descriptor(CF_DIB)]
        );
        assert_eq!(source.sequence(), Some(42));
        assert_eq!(source.read(CF_TEXT), Some(block));
        assert_eq!(source.read(CF_DIB), None);
    }
}
