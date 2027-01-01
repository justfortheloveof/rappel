//! Capture and restore round trips for text, files, images and rich text.

use rappel_core::{FormatRole, Kind, SizeBudget};

use super::fixture::{self, LegacyCodePage};
use super::harness::ShellHarness;
use super::{
    BlockCheck, CF_BITMAP, CF_DIB, CF_DIBV5, CF_HDROP, CF_OEMTEXT, CF_TEXT, CF_UNICODETEXT,
    assert_bundle_matches_snapshot, assert_bytes_match, assert_representation_block,
    assert_restores_block, assert_retained_restored, assert_snapshot_block_bytes, lock_suite,
    retained_blocks, snapshot_format, write_and_await_accepted,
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
    let snapshot = harness.fixture().snapshot();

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

    write_and_await_accepted(CASE, &mut harness, captured, &snapshot);

    let restored = harness.fixture().read_block(CF_UNICODETEXT);
    assert_bytes_match(
        &format!("{CASE}: restored CF_UNICODETEXT"),
        Some(bytes.as_slice()),
        restored.as_deref(),
        &snapshot.summary(),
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
    marker_id: Option<u32>,
}

#[test]
fn image_formats_and_marker_capture_and_restore() {
    let png_id = fixture::register_named_format("PNG");
    let image_png_id = fixture::register_named_format("image/png");
    let marker_id = fixture::register_named_format("CanIncludeInClipboardHistory");
    let marker_block = fixture::dword_zero_block();

    let cases = vec![
        ImageCase {
            name: "CF_DIB bottom-up",
            blocks: vec![(CF_DIB, fixture::dib_bottom_up(4, 3))],
            display_text: format!("{IMAGE_DISPLAY_PREFIX}Image: 4×3, CF_DIB"),
            required_ids: vec![CF_BITMAP, CF_DIB, CF_DIBV5],
            readable_ids: vec![CF_DIB, CF_DIBV5],
            marker_id: None,
        },
        ImageCase {
            name: "CF_DIB top-down negative height",
            blocks: vec![(CF_DIB, fixture::dib_top_down(3, 2))],
            display_text: format!("{IMAGE_DISPLAY_PREFIX}Image: 3×2, CF_DIB"),
            required_ids: vec![CF_BITMAP, CF_DIB, CF_DIBV5],
            readable_ids: vec![CF_DIB, CF_DIBV5],
            marker_id: None,
        },
        ImageCase {
            name: "CF_DIBV5",
            blocks: vec![(CF_DIBV5, fixture::dibv5(5, 4))],
            display_text: format!("{IMAGE_DISPLAY_PREFIX}Image: 5×4, CF_DIBV5"),
            required_ids: vec![CF_DIBV5],
            readable_ids: vec![CF_DIBV5],
            marker_id: None,
        },
        ImageCase {
            name: "registered PNG",
            blocks: vec![(png_id, fixture::png_block(6, 5))],
            display_text: format!("{IMAGE_DISPLAY_PREFIX}Image: 6×5, PNG"),
            required_ids: vec![png_id],
            readable_ids: vec![png_id],
            marker_id: None,
        },
        ImageCase {
            name: "registered image/png",
            blocks: vec![(image_png_id, fixture::png_block(8, 3))],
            display_text: format!("{IMAGE_DISPLAY_PREFIX}Image: 8×3, image/png"),
            required_ids: vec![image_png_id],
            readable_ids: vec![image_png_id],
            marker_id: None,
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
            marker_id: Some(marker_id),
        },
        ImageCase {
            name: "registered PNG invalid header label fallback",
            blocks: vec![(png_id, b"not a png".to_vec())],
            display_text: format!("{IMAGE_DISPLAY_PREFIX}Image: PNG"),
            required_ids: vec![png_id],
            readable_ids: vec![png_id],
            marker_id: None,
        },
    ];

    for case in cases {
        let mut harness = ShellHarness::start(lock_suite(), SizeBudget::default());
        harness
            .fixture()
            .set_blocks(&case.blocks)
            .unwrap_or_else(|error| {
                panic!("{}: could not set clipboard blocks: {error}", case.name)
            });
        let captured = harness.await_capture(case.name);
        let snapshot = harness.fixture().snapshot();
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
            let representation = captured
                .bundle()
                .iter()
                .find(|representation| representation.format_id() == *format_id)
                .unwrap_or_else(|| {
                    panic!(
                        "{}: bundle is missing format {format_id}: {summary}",
                        case.name
                    )
                });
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

        if let Some(marker_id) = case.marker_id {
            let marker = captured
                .bundle()
                .iter()
                .find(|representation| representation.format_id() == marker_id)
                .unwrap_or_else(|| {
                    panic!(
                        "{}: bundle is missing marker format {marker_id}: {summary}",
                        case.name
                    )
                });
            assert_eq!(
                marker.label(),
                "CanIncludeInClipboardHistory",
                "{}: marker label differs: {summary}",
                case.name
            );
            assert_eq!(
                marker.role(),
                FormatRole::Marker,
                "{}: marker role differs: {summary}",
                case.name
            );
            assert_eq!(
                marker.size(),
                Some(4),
                "{}: marker size differs: {summary}",
                case.name
            );
            assert_bytes_match(
                &format!("{}: marker format {marker_id}", case.name),
                Some(marker_block.as_slice()),
                marker.bytes().map(|bytes| bytes.as_ref()),
                &summary,
            );
        }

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
    labeled_ids: Vec<(u32, &'static str)>,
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
            labeled_ids: vec![(html_id, "HTML Format")],
        },
        RichTextCase {
            name: "Rich Text Format only",
            blocks: vec![(rtf_id, fixture::rtf_block("Rappel rich text"))],
            kind: Kind::RichText,
            display_text: "Rich Text Format".to_owned(),
            labeled_ids: vec![(rtf_id, "Rich Text Format")],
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
            labeled_ids: vec![
                (rtf_id, "Rich Text Format"),
                (CF_UNICODETEXT, "CF_UNICODETEXT"),
            ],
        },
    ];

    for case in cases {
        let mut harness = ShellHarness::start(lock_suite(), SizeBudget::default());
        harness
            .fixture()
            .set_blocks(&case.blocks)
            .unwrap_or_else(|error| {
                panic!("{}: could not set clipboard blocks: {error}", case.name)
            });
        let captured = harness.await_capture(case.name);
        let snapshot = harness.fixture().snapshot();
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

        for &(format_id, expected_label) in &case.labeled_ids {
            let representation = captured
                .bundle()
                .iter()
                .find(|representation| representation.format_id() == format_id)
                .unwrap_or_else(|| {
                    panic!(
                        "{}: bundle is missing format {format_id}: {summary}",
                        case.name
                    )
                });
            assert_eq!(
                representation.label(),
                expected_label,
                "{}: label differs for format {format_id}: {summary}",
                case.name
            );
            assert_eq!(
                representation.role(),
                FormatRole::Content,
                "{}: role differs for format {format_id}: {summary}",
                case.name
            );
            assert!(
                representation.is_retained(),
                "{}: format {format_id} was not retained: {summary}",
                case.name
            );
        }

        let retained = retained_blocks(&captured);
        write_and_await_accepted(case.name, &mut harness, captured, &snapshot);
        assert_retained_restored(case.name, &harness, &retained);
    }
}
