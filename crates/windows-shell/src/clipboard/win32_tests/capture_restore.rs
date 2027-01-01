//! Text and file-list capture and restore.

use rappel_core::{CapturedContent, FormatRole, Kind, RestoreOutcome, SizeBudget};

use super::fixture::{self, FormatSnapshot, LegacyCodePage, Snapshot};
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
const FILE_DISPLAY_PREFIX: &str = "\u{f4a5} File:\n";
const FILES_DISPLAY_PREFIX: &str = "\u{f4a5} Files:\n";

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

#[test]
fn legacy_ansi_and_oem_text_round_trip() {
    let legacy = fixture::legacy_text();
    let cases = [
        ("CF_TEXT ANSI", CF_TEXT, "CF_TEXT", legacy.ansi.as_slice()),
        (
            "CF_OEMTEXT OEM",
            CF_OEMTEXT,
            "CF_OEMTEXT",
            legacy.oem.as_slice(),
        ),
    ];

    for (case, format_id, label, encoded) in cases {
        let mut bytes = encoded.to_vec();
        bytes.extend_from_slice(&[0, 0, 0]);

        let mut harness = ShellHarness::start(lock_suite(), SizeBudget::default());
        harness.fixture().set_block(format_id, &bytes);
        let captured = harness.await_capture(case);
        let snapshot = harness.fixture().snapshot();

        assert_eq!(
            captured.kind(),
            Kind::Text,
            "{case}: capture kind differs: {}",
            snapshot.summary()
        );
        assert_eq!(
            captured.display_text(),
            legacy.text.as_str(),
            "{case}: display text differs: {}",
            snapshot.summary()
        );
        let check = BlockCheck {
            case,
            format_id,
            label,
            bytes: &bytes,
            snapshot: &snapshot,
        };
        assert_representation_block(&captured, &check);
        assert_restores_block(&mut harness, captured, &check);
    }
}

#[test]
fn hdrop_files_capture_and_restore() {
    for case in hdrop_cases() {
        let mut harness = ShellHarness::start(lock_suite(), SizeBudget::default());
        harness.fixture().set_block(CF_HDROP, &case.block);
        let captured = harness.await_capture(case.name);
        let snapshot = harness.fixture().snapshot();

        assert_eq!(
            captured.kind(),
            case.kind,
            "{}: capture kind differs: {}",
            case.name,
            snapshot.summary()
        );
        assert_eq!(
            captured.file_count(),
            case.file_count,
            "{}: file count differs: {}",
            case.name,
            snapshot.summary()
        );
        assert!(
            captured.display_text() == case.display_text,
            "{}: display text differs (expected {} bytes, got {} bytes): {}",
            case.name,
            case.display_text.len(),
            captured.display_text().len(),
            snapshot.summary()
        );
        let check = BlockCheck {
            case: case.name,
            format_id: CF_HDROP,
            label: "CF_HDROP",
            bytes: &case.block,
            snapshot: &snapshot,
        };
        assert_representation_block(&captured, &check);
        assert_restores_block(&mut harness, captured, &check);
    }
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

struct HdropCase {
    name: &'static str,
    block: Vec<u8>,
    kind: Kind,
    display_text: String,
    file_count: Option<usize>,
}

fn hdrop_cases() -> Vec<HdropCase> {
    const LARGE_PATH_COUNT: usize = 400;
    // All generated paths are 191 bytes; 341 complete paths fit under the cap.
    const LARGE_SHOWN_COUNT: usize = 341;

    let wide_single = vec![r"C:\Users\Rappel\single-file.txt".to_owned()];
    let wide_many = vec![
        r"C:\Users\Rappel\Documents\café.txt".to_owned(),
        r"C:\Users\Rappel\Documents\日本語.txt".to_owned(),
        r"C:\Users\Rappel\Documents\😀.txt".to_owned(),
    ];
    let legacy = fixture::legacy_text();
    let ansi_paths = vec![
        format!(r"C:\Users\{}\notes.txt", legacy.text),
        format!(r"C:\Users\{}\archive\notes.txt", legacy.text),
    ];
    let large_paths: Vec<String> = (0..LARGE_PATH_COUNT).map(large_path).collect();
    assert!(
        large_paths.join("\n").len() > 64 * 1024,
        "the large path list must exceed the 64 KiB Display text cap"
    );
    let large_display = format!(
        "{FILES_DISPLAY_PREFIX}{}\nand {} more",
        large_paths[..LARGE_SHOWN_COUNT].join("\n"),
        large_paths.len() - LARGE_SHOWN_COUNT
    );

    vec![
        valid_hdrop_case(
            "CF_HDROP wide single path",
            &wide_single,
            fixture::dropfiles_wide(&as_strs(&wide_single)),
        ),
        valid_hdrop_case(
            "CF_HDROP wide many non-ASCII paths",
            &wide_many,
            fixture::dropfiles_wide(&as_strs(&wide_many)),
        ),
        valid_hdrop_case(
            "CF_HDROP ANSI non-ASCII paths",
            &ansi_paths,
            fixture::dropfiles_ansi(&as_strs(&ansi_paths), LegacyCodePage::Ansi),
        ),
        HdropCase {
            name: "CF_HDROP over 64 KiB path list",
            block: fixture::dropfiles_wide(&as_strs(&large_paths)),
            kind: Kind::Files,
            display_text: large_display,
            file_count: Some(large_paths.len()),
        },
        HdropCase {
            name: "CF_HDROP truncated wide path list",
            block: fixture::truncated_wide_dropfiles(r"C:\Users\Rappel\truncated.txt"),
            kind: Kind::Other,
            display_text: "CF_HDROP".to_owned(),
            file_count: None,
        },
    ]
}

fn valid_hdrop_case(name: &'static str, paths: &[String], block: Vec<u8>) -> HdropCase {
    HdropCase {
        name,
        block,
        kind: Kind::Files,
        display_text: joined_file_display(paths),
        file_count: Some(paths.len()),
    }
}

fn joined_file_display(paths: &[String]) -> String {
    let prefix = if paths.len() == 1 {
        FILE_DISPLAY_PREFIX
    } else {
        FILES_DISPLAY_PREFIX
    };
    format!("{prefix}{}", paths.join("\n"))
}

fn as_strs(paths: &[String]) -> Vec<&str> {
    paths.iter().map(String::as_str).collect()
}

fn large_path(index: usize) -> String {
    const FILLER: &str = concat!(
        "abcdefghijklmnopqrstuvwxyz0123456789",
        "abcdefghijklmnopqrstuvwxyz0123456789",
        "abcdefghijklmnopqrstuvwxyz0123456789",
        "0123456789abcdefghijklmnopqrst",
    );
    format!(r"C:\Users\Rappel\Documents\{FILLER}\project-{index:03}\report-{index:03}.txt")
}

struct BlockCheck<'a> {
    case: &'a str,
    format_id: u32,
    label: &'a str,
    bytes: &'a [u8],
    snapshot: &'a Snapshot,
}

fn assert_representation_block(captured: &CapturedContent, check: &BlockCheck<'_>) {
    let format_id = check.format_id;
    let snapshot = check.snapshot;
    let summary = snapshot.summary();
    let representation = captured
        .bundle()
        .iter()
        .find(|representation| representation.format_id() == format_id)
        .unwrap_or_else(|| {
            panic!(
                "{}: bundle does not contain format {format_id}: {summary}",
                check.case
            )
        });
    assert_eq!(
        representation.label(),
        check.label,
        "{}: label differs for format {format_id}: {summary}",
        check.case
    );
    assert_eq!(
        representation.role(),
        FormatRole::Content,
        "{}: role differs for format {format_id}: {summary}",
        check.case
    );
    assert_eq!(
        representation.size(),
        Some(check.bytes.len() as u64),
        "{}: size differs for format {format_id}: {summary}",
        check.case
    );
    assert!(
        representation.is_retained(),
        "{}: format {format_id} was not retained: {summary}",
        check.case
    );
    let bytes = representation
        .bytes()
        .unwrap_or_else(|| panic!("{}: format {format_id} has no bytes: {summary}", check.case));
    assert!(
        &bytes[..] == check.bytes,
        "{}: retained bytes differ for format {format_id} \
         (expected {} bytes, got {} bytes): {summary}",
        check.case,
        check.bytes.len(),
        bytes.len()
    );
}

fn assert_restores_block(
    harness: &mut ShellHarness,
    captured: CapturedContent,
    check: &BlockCheck<'_>,
) {
    let format_id = check.format_id;
    let snapshot = check.snapshot;
    let summary = snapshot.summary();
    let write_result = harness.write(captured);
    assert!(
        write_result.is_ok(),
        "{}: write failed: {write_result:?}; {summary}",
        check.case
    );
    let outcome = harness.await_restore_outcome(check.case);
    assert_eq!(
        outcome,
        RestoreOutcome::Accepted,
        "{}: restore outcome differs: {summary}",
        check.case
    );
    let restored = harness.fixture().read_block(format_id).unwrap_or_else(|| {
        panic!(
            "{}: restored format {format_id} is missing: {summary}",
            check.case
        )
    });
    assert!(
        restored.as_slice() == check.bytes,
        "{}: restored bytes differ for format {format_id} \
         (expected {} bytes, got {} bytes): {summary}",
        check.case,
        check.bytes.len(),
        restored.len()
    );
}
