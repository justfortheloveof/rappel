//! Unicode text capture and restore row.

use rappel_core::{FormatRole, Kind, RestoreOutcome, SizeBudget};

use super::fixture::FormatSnapshot;
use super::harness::ShellHarness;
use super::lock_suite;

const CF_TEXT: u32 = 1;
const CF_OEMTEXT: u32 = 7;
const CF_UNICODETEXT: u32 = 13;
const CF_LOCALE: u32 = 16;

const TEXT: &str = "Rappel café 😀 text";

#[test]
fn r_cr1_unicode_text_round_trip() {
    let _suite = lock_suite();
    let mut harness = ShellHarness::start(SizeBudget::default());

    let mut units: Vec<u16> = TEXT.encode_utf16().collect();
    units.extend([0, 0, 0]);
    let bytes: Vec<u8> = units.iter().flat_map(|unit| unit.to_le_bytes()).collect();

    harness.fixture().set_block(CF_UNICODETEXT, &bytes);
    let snapshot = harness.fixture().snapshot();

    let original = snapshot
        .formats
        .iter()
        .find(|format| format.id == CF_UNICODETEXT)
        .unwrap_or_else(|| {
            panic!(
                "R-CR1: snapshot does not contain CF_UNICODETEXT: {}",
                snapshot.summary()
            )
        });
    assert_eq!(
        original.bytes.as_deref(),
        Some(bytes.as_slice()),
        "R-CR1: snapshot CF_UNICODETEXT bytes differ: {}",
        snapshot.summary()
    );

    let captured = harness.await_capture("R-CR1");

    assert_eq!(
        captured.kind(),
        Kind::Text,
        "R-CR1: capture kind differs: {}",
        snapshot.summary()
    );
    assert_eq!(
        captured.display_text(),
        TEXT,
        "R-CR1: display text differs: {}",
        snapshot.summary()
    );

    assert!(
        snapshot.formats.len() <= 256,
        "R-CR1: snapshot has more than 256 formats: {}",
        snapshot.summary()
    );
    assert_eq!(
        captured.bundle().len(),
        snapshot.formats.len(),
        "R-CR1: bundle length differs from snapshot: {}",
        snapshot.summary()
    );

    for (index, (representation, format)) in
        captured.bundle().iter().zip(&snapshot.formats).enumerate()
    {
        let context = format!(
            "R-CR1: representation {index} format {} disagrees with snapshot: {}",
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
                "R-CR1: snapshot format {} has no size: {}",
                format.id,
                snapshot.summary()
            );
            if format.bytes.as_ref().is_some_and(|bytes| !bytes.is_empty()) {
                assert!(
                    representation.is_retained(),
                    "R-CR1: small non-empty format {} was not retained: {}",
                    format.id,
                    snapshot.summary()
                );
            }
        }
    }

    let write_result = harness.write(captured);
    assert!(
        write_result.is_ok(),
        "R-CR1: write failed: {write_result:?}; {}",
        snapshot.summary()
    );

    let outcome = harness.await_restore_outcome("R-CR1");
    assert_eq!(
        outcome,
        RestoreOutcome::Accepted,
        "R-CR1: restore outcome differs: {}",
        snapshot.summary()
    );

    let restored = harness.fixture().read_block(CF_UNICODETEXT);
    assert_eq!(
        restored.as_deref(),
        Some(bytes.as_slice()),
        "R-CR1: restored CF_UNICODETEXT bytes differ: {}",
        snapshot.summary()
    );
}

fn expected_label(format: &FormatSnapshot) -> String {
    if let Some(name) = &format.name {
        return name.clone();
    }
    match format.id {
        CF_TEXT => "CF_TEXT".to_owned(),
        2 => "CF_BITMAP".to_owned(),
        3 => "CF_METAFILEPICT".to_owned(),
        CF_OEMTEXT => "CF_OEMTEXT".to_owned(),
        8 => "CF_DIB".to_owned(),
        9 => "CF_PALETTE".to_owned(),
        CF_UNICODETEXT => "CF_UNICODETEXT".to_owned(),
        14 => "CF_ENHMETAFILE".to_owned(),
        15 => "CF_HDROP".to_owned(),
        CF_LOCALE => "CF_LOCALE".to_owned(),
        17 => "CF_DIBV5".to_owned(),
        0x0080 => "CF_OWNERDISPLAY".to_owned(),
        0x0081 => "CF_DSPTEXT".to_owned(),
        0x0082 => "CF_DSPBITMAP".to_owned(),
        0x0083 => "CF_DSPMETAFILEPICT".to_owned(),
        0x008E => "CF_DSPENHMETAFILE".to_owned(),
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
        2 | 3 | 9 | 14 | 0x0080 | 0x0081 | 0x0082 | 0x0083 | 0x008E
    ) || (0x0300..=0x03FF).contains(&id)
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
