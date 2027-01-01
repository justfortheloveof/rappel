//! Unicode text capture and restore.

use rappel_core::{FormatRole, Kind, RestoreOutcome, SizeBudget};

use super::fixture::FormatSnapshot;
use super::harness::ShellHarness;
use super::lock_suite;

const CF_TEXT: u32 = 1;
const CF_BITMAP: u32 = 2;
const CF_METAFILEPICT: u32 = 3;
const CF_OEMTEXT: u32 = 7;
const CF_DIB: u32 = 8;
const CF_PALETTE: u32 = 9;
const CF_UNICODETEXT: u32 = 13;
const CF_ENHMETAFILE: u32 = 14;
const CF_HDROP: u32 = 15;
const CF_LOCALE: u32 = 16;
const CF_DIBV5: u32 = 17;
const CF_OWNERDISPLAY: u32 = 0x0080;
const CF_DSPTEXT: u32 = 0x0081;
const CF_DSPBITMAP: u32 = 0x0082;
const CF_DSPMETAFILEPICT: u32 = 0x0083;
const CF_DSPENHMETAFILE: u32 = 0x008E;
const CF_GDIOBJFIRST: u32 = 0x0300;
const CF_GDIOBJLAST: u32 = 0x03FF;

const CASE: &str = "unicode text round trip";
const TEXT: &str = "Rappel café 😀 text";

#[test]
fn unicode_text_round_trip() {
    let mut harness = ShellHarness::start(lock_suite(), SizeBudget::default());

    let mut units: Vec<u16> = TEXT.encode_utf16().collect();
    units.extend([0, 0, 0]);
    let bytes: Vec<u8> = units.iter().flat_map(|unit| unit.to_le_bytes()).collect();

    harness.fixture().set_block(CF_UNICODETEXT, &bytes);
    let captured = harness.await_capture(CASE);
    let snapshot = harness.fixture().snapshot();

    let original = snapshot
        .formats
        .iter()
        .find(|format| format.id == CF_UNICODETEXT)
        .unwrap_or_else(|| {
            panic!(
                "{CASE}: snapshot does not contain CF_UNICODETEXT: {}",
                snapshot.summary()
            )
        });
    assert_eq!(
        original.bytes.as_deref(),
        Some(bytes.as_slice()),
        "{CASE}: snapshot CF_UNICODETEXT bytes differ: {}",
        snapshot.summary()
    );

    assert_eq!(
        captured.kind(),
        Kind::Text,
        "{CASE}: capture kind differs: {}",
        snapshot.summary()
    );
    assert_eq!(
        captured.display_text(),
        TEXT,
        "{CASE}: display text differs: {}",
        snapshot.summary()
    );

    assert!(
        snapshot.formats.len() <= 256,
        "{CASE}: snapshot has more than 256 formats: {}",
        snapshot.summary()
    );
    assert_eq!(
        captured.bundle().len(),
        snapshot.formats.len(),
        "{CASE}: bundle length differs from snapshot: {}",
        snapshot.summary()
    );

    for (index, (representation, format)) in
        captured.bundle().iter().zip(&snapshot.formats).enumerate()
    {
        let context = format!(
            "{CASE}: representation {index} format {} disagrees with snapshot: {}",
            representation.format_id(),
            snapshot.summary()
        );
        let expected_role = expected_role(format);

        assert_eq!(representation.format_id(), format.id, "{context}");
        assert_eq!(representation.label(), expected_label(format), "{context}");
        assert_eq!(
            representation.size(),
            expected_size(format, expected_role),
            "{context}"
        );
        assert_eq!(
            representation.bytes().map(|bytes| bytes.as_ref()),
            expected_bytes(format, expected_role),
            "{context}"
        );
        assert_eq!(representation.role(), expected_role, "{context}");
        assert!(!representation.is_process_local_reference(), "{context}");
        if expected_role != FormatRole::Denied {
            assert!(
                format.size.is_some(),
                "{CASE}: snapshot format {} has no size: {}",
                format.id,
                snapshot.summary()
            );
            if format.bytes.as_ref().is_some_and(|bytes| !bytes.is_empty()) {
                assert!(
                    representation.is_retained(),
                    "{CASE}: small non-empty format {} was not retained: {}",
                    format.id,
                    snapshot.summary()
                );
            }
        }
    }

    let write_result = harness.write(captured);
    assert!(
        write_result.is_ok(),
        "{CASE}: write failed: {write_result:?}; {}",
        snapshot.summary()
    );

    let outcome = harness.await_restore_outcome(CASE);
    assert_eq!(
        outcome,
        RestoreOutcome::Accepted,
        "{CASE}: restore outcome differs: {}",
        snapshot.summary()
    );

    let restored = harness.fixture().read_block(CF_UNICODETEXT);
    assert_eq!(
        restored.as_deref(),
        Some(bytes.as_slice()),
        "{CASE}: restored CF_UNICODETEXT bytes differ: {}",
        snapshot.summary()
    );
}

fn expected_label(format: &FormatSnapshot) -> String {
    if let Some(name) = &format.name {
        return name.clone();
    }
    match format.id {
        CF_TEXT => "CF_TEXT".to_owned(),
        CF_BITMAP => "CF_BITMAP".to_owned(),
        CF_METAFILEPICT => "CF_METAFILEPICT".to_owned(),
        CF_OEMTEXT => "CF_OEMTEXT".to_owned(),
        CF_DIB => "CF_DIB".to_owned(),
        CF_PALETTE => "CF_PALETTE".to_owned(),
        CF_UNICODETEXT => "CF_UNICODETEXT".to_owned(),
        CF_ENHMETAFILE => "CF_ENHMETAFILE".to_owned(),
        CF_HDROP => "CF_HDROP".to_owned(),
        CF_LOCALE => "CF_LOCALE".to_owned(),
        CF_DIBV5 => "CF_DIBV5".to_owned(),
        CF_OWNERDISPLAY => "CF_OWNERDISPLAY".to_owned(),
        CF_DSPTEXT => "CF_DSPTEXT".to_owned(),
        CF_DSPBITMAP => "CF_DSPBITMAP".to_owned(),
        CF_DSPMETAFILEPICT => "CF_DSPMETAFILEPICT".to_owned(),
        CF_DSPENHMETAFILE => "CF_DSPENHMETAFILE".to_owned(),
        id => format!("Format 0x{id:04X}"),
    }
}

fn expected_role(format: &FormatSnapshot) -> FormatRole {
    if is_denied_format(format.id) {
        return FormatRole::Denied;
    }
    if format.name.as_deref().is_some_and(is_marker_name) {
        return FormatRole::Marker;
    }
    if format.id == CF_LOCALE {
        return FormatRole::Context;
    }
    FormatRole::Content
}

fn is_denied_format(id: u32) -> bool {
    matches!(
        id,
        CF_BITMAP
            | CF_METAFILEPICT
            | CF_PALETTE
            | CF_ENHMETAFILE
            | CF_OWNERDISPLAY
            | CF_DSPTEXT
            | CF_DSPBITMAP
            | CF_DSPMETAFILEPICT
            | CF_DSPENHMETAFILE
    ) || (CF_GDIOBJFIRST..=CF_GDIOBJLAST).contains(&id)
}

fn is_marker_name(name: &str) -> bool {
    const MARKERS: [&str; 3] = [
        "ExcludeClipboardContentFromMonitorProcessing",
        "Clipboard Viewer Ignore",
        "CanIncludeInClipboardHistory",
    ];
    MARKERS
        .iter()
        .any(|marker| name.eq_ignore_ascii_case(marker))
}

fn expected_size(format: &FormatSnapshot, role: FormatRole) -> Option<u64> {
    if role == FormatRole::Denied {
        None
    } else {
        format.size
    }
}

fn expected_bytes(format: &FormatSnapshot, role: FormatRole) -> Option<&[u8]> {
    if role == FormatRole::Denied {
        return None;
    }
    format.bytes.as_deref().filter(|bytes| !bytes.is_empty())
}
