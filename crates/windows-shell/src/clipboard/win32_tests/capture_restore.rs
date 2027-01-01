//! Capture and restore round trips for text, files, images and rich text.

use rappel_core::{Kind, SizeBudget};

use super::super::capture_policy::{CodePage, TextDecoder};
use super::super::win32_decoder::Win32TextDecoder;
use super::fixture::{self, LegacyCodePage};
use super::harness::ShellHarness;
use super::{
    BlockCheck, CF_BITMAP, CF_DIB, CF_DIBV5, CF_HDROP, CF_LOCALE, CF_OEMTEXT, CF_TEXT,
    CF_UNICODETEXT, assert_bundle_matches_snapshot, assert_bytes_match,
    assert_representation_block, assert_restores_block, assert_retained_restore_order,
    assert_retained_restored, assert_retained_restored_in, assert_snapshot_block_bytes,
    bundle_representation, lock_suite, retained_blocks, snapshot_format, write_and_await_accepted,
    write_rejected_without_clipboard_change,
};

const CASE: &str = "unicode text round trip";
const TEXT: &str = "Rappel café 😀 text";
const IMAGE_DISPLAY_PREFIX: &str = "\u{f4e5} ";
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
    let snapshot = harness.fixture().snapshot(CASE);

    assert_snapshot_block_bytes(CASE, &snapshot, CF_UNICODETEXT, &bytes);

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

    assert_bundle_matches_snapshot(CASE, &captured, &snapshot);

    let check = BlockCheck {
        case: CASE,
        format_id: CF_UNICODETEXT,
        label: "CF_UNICODETEXT",
        bytes: &bytes,
        snapshot: &snapshot,
    };
    assert_restores_block(&mut harness, captured, &check);
}

#[test]
fn legacy_ansi_and_oem_text_round_trip() {
    let legacy = fixture::legacy_text();
    let decoder = Win32TextDecoder;
    let cases = [
        (
            "CF_TEXT ANSI",
            CF_TEXT,
            "CF_TEXT",
            legacy.ansi.as_slice(),
            CodePage::Ansi,
        ),
        (
            "CF_OEMTEXT OEM",
            CF_OEMTEXT,
            "CF_OEMTEXT",
            legacy.oem.as_slice(),
            CodePage::Oem,
        ),
    ];

    for (case, format_id, label, encoded, code_page) in cases {
        assert_eq!(
            decoder.decode(encoded, code_page),
            legacy.text,
            "{case}: Win32TextDecoder::decode differs"
        );
        assert_eq!(
            decoder.decoded_len(encoded, code_page),
            legacy.text.len(),
            "{case}: Win32TextDecoder::decoded_len differs"
        );

        let mut bytes = encoded.to_vec();
        bytes.extend_from_slice(&[0, 0, 0]);

        let mut harness = ShellHarness::start(lock_suite(), SizeBudget::default());
        harness.fixture().set_block(format_id, &bytes);
        let captured = harness.await_capture(case);
        let snapshot = harness.fixture().snapshot(case);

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
        let snapshot = harness.fixture().snapshot(case.name);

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

struct ImageCase {
    name: &'static str,
    blocks: Vec<(u32, Vec<u8>)>,
    display_text: String,
    required_ids: Vec<u32>,
    readable_ids: Vec<u32>,
}

#[test]
fn image_formats_and_marker_capture_and_restore() {
    let png_id = fixture::register_named_format("PNG");
    let image_png_id = fixture::register_named_format("image/png");
    let marker_id = fixture::register_named_format(fixture::CAN_INCLUDE_IN_HISTORY_MARKER);
    let marker_block = fixture::marker_block(fixture::CAN_INCLUDE_IN_HISTORY_MARKER);

    let cases = vec![
        ImageCase {
            name: "CF_DIB bottom-up",
            blocks: vec![(CF_DIB, fixture::dib_bottom_up(4, 3))],
            display_text: format!("{IMAGE_DISPLAY_PREFIX}Image: 4×3, CF_DIB"),
            required_ids: vec![CF_BITMAP, CF_DIB, CF_DIBV5],
            readable_ids: vec![CF_DIB, CF_DIBV5],
        },
        ImageCase {
            name: "CF_DIB top-down negative height",
            blocks: vec![(CF_DIB, fixture::dib_top_down(3, 2))],
            display_text: format!("{IMAGE_DISPLAY_PREFIX}Image: 3×2, CF_DIB"),
            required_ids: vec![CF_BITMAP, CF_DIB, CF_DIBV5],
            readable_ids: vec![CF_DIB, CF_DIBV5],
        },
        ImageCase {
            name: "CF_DIBV5",
            blocks: vec![(CF_DIBV5, fixture::dibv5(5, 4))],
            display_text: format!("{IMAGE_DISPLAY_PREFIX}Image: 5×4, CF_DIBV5"),
            required_ids: vec![CF_DIBV5],
            readable_ids: vec![CF_DIBV5],
        },
        ImageCase {
            name: "registered PNG",
            blocks: vec![(png_id, fixture::png_block(6, 5))],
            display_text: format!("{IMAGE_DISPLAY_PREFIX}Image: 6×5, PNG"),
            required_ids: vec![png_id],
            readable_ids: vec![png_id],
        },
        ImageCase {
            name: "registered image/png",
            blocks: vec![(image_png_id, fixture::png_block(8, 3))],
            display_text: format!("{IMAGE_DISPLAY_PREFIX}Image: 8×3, image/png"),
            required_ids: vec![image_png_id],
            readable_ids: vec![image_png_id],
        },
        ImageCase {
            name: "registered PNG with CanIncludeInClipboardHistory marker",
            blocks: vec![
                (png_id, fixture::png_block(7, 2)),
                (marker_id, marker_block.clone()),
            ],
            display_text: format!("{IMAGE_DISPLAY_PREFIX}Image: 7×2, PNG"),
            required_ids: vec![png_id, marker_id],
            readable_ids: vec![png_id, marker_id],
        },
        ImageCase {
            name: "registered PNG invalid header label fallback",
            blocks: vec![(png_id, b"not a png".to_vec())],
            display_text: format!("{IMAGE_DISPLAY_PREFIX}Image: PNG"),
            required_ids: vec![png_id],
            readable_ids: vec![png_id],
        },
    ];

    for case in cases {
        let mut harness = ShellHarness::start(lock_suite(), SizeBudget::default());
        harness.set_blocks(case.name, &case.blocks);
        let captured = harness.await_capture(case.name);
        let snapshot = harness.fixture().snapshot(case.name);
        let summary = snapshot.summary();

        for (format_id, bytes) in &case.blocks {
            assert_snapshot_block_bytes(case.name, &snapshot, *format_id, bytes);
        }
        for format_id in &case.required_ids {
            snapshot_format(case.name, &snapshot, *format_id);
        }
        for format_id in &case.readable_ids {
            let format = snapshot_format(case.name, &snapshot, *format_id);
            assert!(
                format.bytes.as_ref().is_some_and(|bytes| !bytes.is_empty()),
                "{}: snapshot format {format_id} has no readable bytes: {summary}",
                case.name
            );
            let representation = bundle_representation(case.name, &captured, *format_id, &summary);
            assert!(
                representation.is_retained(),
                "{}: format {format_id} was not retained: {summary}",
                case.name
            );
        }
        assert_eq!(
            captured.kind(),
            Kind::Image,
            "{}: capture kind differs: {summary}",
            case.name
        );
        assert_eq!(
            captured.display_text(),
            case.display_text.as_str(),
            "{}: display text differs: {summary}",
            case.name
        );
        assert_eq!(
            captured.file_count(),
            None,
            "{}: file count differs: {summary}",
            case.name
        );
        assert_bundle_matches_snapshot(case.name, &captured, &snapshot);

        let retained = retained_blocks(&captured);
        write_and_await_accepted(case.name, &mut harness, captured, &snapshot);
        assert_retained_restored(case.name, &harness, &retained);
    }
}

struct RichTextCase {
    name: &'static str,
    blocks: Vec<(u32, Vec<u8>)>,
    kind: Kind,
    display_text: String,
}

#[test]
fn rich_text_formats_capture_and_restore() {
    const PLAIN_TEXT: &str = "Plain text beside rich text";
    let html_id = fixture::register_named_format("HTML Format");
    let rtf_id = fixture::register_named_format("Rich Text Format");

    let cases = vec![
        RichTextCase {
            name: "HTML Format only",
            blocks: vec![(
                html_id,
                fixture::html_format_block("<p>Rappel <b>rich</b> text</p>"),
            )],
            kind: Kind::RichText,
            display_text: "HTML Format".to_owned(),
        },
        RichTextCase {
            name: "Rich Text Format only",
            blocks: vec![(rtf_id, fixture::rtf_block("Rappel rich text"))],
            kind: Kind::RichText,
            display_text: "Rich Text Format".to_owned(),
        },
        RichTextCase {
            name: "Rich Text Format beside plain text",
            blocks: vec![
                (
                    rtf_id,
                    fixture::rtf_block("Rappel rich text beside plain text"),
                ),
                (CF_UNICODETEXT, fixture::utf16_text_block(PLAIN_TEXT)),
            ],
            kind: Kind::Text,
            display_text: PLAIN_TEXT.to_owned(),
        },
    ];

    for case in cases {
        let mut harness = ShellHarness::start(lock_suite(), SizeBudget::default());
        harness.set_blocks(case.name, &case.blocks);
        let captured = harness.await_capture(case.name);
        let snapshot = harness.fixture().snapshot(case.name);
        let summary = snapshot.summary();

        for (format_id, bytes) in &case.blocks {
            assert_snapshot_block_bytes(case.name, &snapshot, *format_id, bytes);
        }
        assert_eq!(
            captured.kind(),
            case.kind,
            "{}: capture kind differs: {summary}",
            case.name
        );
        assert_eq!(
            captured.display_text(),
            case.display_text.as_str(),
            "{}: display text differs: {summary}",
            case.name
        );
        assert_bundle_matches_snapshot(case.name, &captured, &snapshot);

        let retained = retained_blocks(&captured);
        write_and_await_accepted(case.name, &mut harness, captured, &snapshot);
        assert_retained_restored(case.name, &harness, &retained);
    }
}

#[test]
fn registered_formats_markers_and_context_capture_and_restore() {
    const CASE: &str = "registered formats, markers and context";
    const TEXT: &str = "Rappel registered-format copy";

    let mut harness = ShellHarness::start(lock_suite(), SizeBudget::default());
    let first_custom = fixture::register_format("MixedCaseFirst");
    let second_custom = fixture::register_format("MixedCaseSecond");
    let exclude_id = fixture::register_named_format(fixture::EXCLUDE_FROM_MONITORING_MARKER);
    let viewer_ignore_id = fixture::register_named_format(fixture::CLIPBOARD_VIEWER_IGNORE_MARKER);
    let history_id = fixture::register_named_format(fixture::CAN_INCLUDE_IN_HISTORY_MARKER);

    let first_custom_block = b"first custom mixed-case payload".to_vec();
    let second_custom_block = b"second custom mixed-case payload".to_vec();
    let exclude_block = fixture::marker_block(fixture::EXCLUDE_FROM_MONITORING_MARKER);
    let viewer_ignore_block = fixture::marker_block(fixture::CLIPBOARD_VIEWER_IGNORE_MARKER);
    let history_block = fixture::marker_block(fixture::CAN_INCLUDE_IN_HISTORY_MARKER);
    let expected_history_block = fixture::dword_block(0);
    let locale_block = fixture::cf_locale_block(0x0409);
    let text_block = fixture::utf16_text_block(TEXT);

    let blocks = vec![
        (first_custom.id, first_custom_block.clone()),
        (exclude_id, exclude_block.clone()),
        (second_custom.id, second_custom_block.clone()),
        (viewer_ignore_id, viewer_ignore_block.clone()),
        (CF_LOCALE, locale_block.clone()),
        (history_id, history_block.clone()),
        (CF_UNICODETEXT, text_block.clone()),
    ];

    harness.set_blocks(CASE, &blocks);
    let captured = harness.await_capture(CASE);
    let snapshot = harness.fixture().snapshot(CASE);
    let summary = snapshot.summary();

    for (format_id, bytes) in &blocks {
        assert_snapshot_block_bytes(CASE, &snapshot, *format_id, bytes);
    }

    let fixture_ids: Vec<u32> = blocks.iter().map(|(format_id, _)| *format_id).collect();
    let synthesized: Vec<u32> = snapshot
        .formats
        .iter()
        .filter(|format| !fixture_ids.contains(&format.id))
        .map(|format| format.id)
        .collect();
    assert!(
        !synthesized.is_empty(),
        "{CASE}: expected OS-synthesized formats after close: {summary}"
    );

    assert_eq!(
        captured.kind(),
        Kind::Text,
        "{CASE}: capture kind differs: {summary}"
    );
    assert_eq!(
        captured.display_text(),
        TEXT,
        "{CASE}: display text differs: {summary}"
    );

    for custom in [&first_custom, &second_custom] {
        let entry = snapshot_format(CASE, &snapshot, custom.id);
        assert_eq!(
            entry.name.as_deref(),
            Some(custom.name.as_str()),
            "{CASE}: snapshot registered name for format {} differs: {summary}",
            custom.id
        );
    }

    assert_bundle_matches_snapshot(CASE, &captured, &snapshot);

    let retained = retained_blocks(&captured);
    write_and_await_accepted(CASE, &mut harness, captured, &snapshot);
    let restored = harness.fixture().snapshot(CASE);
    let restored_summary = restored.summary();
    assert_retained_restore_order(CASE, &restored, &retained);
    assert_retained_restored_in(CASE, &restored, &retained);
    let restored_history = snapshot_format(CASE, &restored, history_id);
    assert_bytes_match(
        &format!("{CASE}: restored CanIncludeInClipboardHistory DWORD 0"),
        Some(expected_history_block.as_slice()),
        restored_history.bytes.as_deref(),
        &restored_summary,
    );
}

struct ViewOnlyCase {
    name: String,
    label: &'static str,
    format_id: u32,
    block: Vec<u8>,
}

#[test]
fn view_only_marker_and_context_copies() {
    let mut cases = Vec::new();
    for marker_name in fixture::MARKERS {
        cases.push(ViewOnlyCase {
            name: format!("{marker_name} marker only"),
            label: marker_name,
            format_id: fixture::register_named_format(marker_name),
            block: fixture::marker_block(marker_name),
        });
    }
    cases.push(ViewOnlyCase {
        name: "CF_LOCALE only".to_owned(),
        label: "CF_LOCALE",
        format_id: CF_LOCALE,
        block: fixture::cf_locale_block(0x0409),
    });

    for case in cases {
        let name = case.name.as_str();
        let mut harness = ShellHarness::start(lock_suite(), SizeBudget::default());
        harness.set_blocks(name, &[(case.format_id, case.block.clone())]);
        let captured = harness.await_capture(name);
        let snapshot = harness.fixture().snapshot(name);
        let summary = snapshot.summary();

        assert!(
            !captured.is_restorable(),
            "{name}: capture is restorable but should be view-only: {summary}"
        );
        assert_eq!(
            captured.display_text(),
            case.label,
            "{name}: display text differs: {summary}"
        );
        assert_eq!(
            captured.kind(),
            Kind::Other,
            "{name}: capture kind differs: {summary}"
        );
        assert_snapshot_block_bytes(name, &snapshot, case.format_id, &case.block);
        assert_bundle_matches_snapshot(name, &captured, &snapshot);
        assert!(
            !captured.bundle().is_empty(),
            "{name}: Bundle has no representation: {summary}"
        );

        write_rejected_without_clipboard_change(name, &mut harness, captured, &snapshot);
    }
}
