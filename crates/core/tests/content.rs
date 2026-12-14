use std::sync::Arc;
use std::time::Duration;

use rappel_core::{
    Bundle, Capture, CapturedContent, ContentFingerprint, Entry, Kind, Picker, RecencyTime,
    Representation, RestoreOutcome, Settings,
};

fn plain(format_id: u32, label: &str) -> Representation {
    Representation::new(format_id, label, Some(3), Some(Arc::from(&[1u8, 2, 3][..])))
}

/// A retained block carrying `bytes`, named by `label`.
fn retained(format_id: u32, label: &str, bytes: &[u8]) -> Representation {
    Representation::new(
        format_id,
        label,
        Some(bytes.len() as u64),
        Some(Arc::from(bytes)),
    )
}

/// A format observed on the clipboard whose bytes Rappel did not keep.
fn unretained(format_id: u32, label: &str) -> Representation {
    Representation::new(format_id, label, Some(64), None)
}

/// A fingerprint built from the given read blocks, none of them a process-local
/// reference.
fn fingerprint_of_blocks(blocks: &[(u32, &[u8])]) -> ContentFingerprint {
    let mut builder = ContentFingerprint::builder();
    for (format_id, bytes) in blocks {
        builder.block(*format_id, "", bytes);
    }
    builder.finish()
}

/// A fingerprint folding one unread block's format id and reported size.
fn fingerprint_of_unread(format_id: u32, size: Option<u64>) -> ContentFingerprint {
    let mut builder = ContentFingerprint::builder();
    builder.unread(format_id, "", size);
    builder.finish()
}

/// A fingerprint folding one `DataObject` component beside one `PNG` block.
fn fingerprint_with_data_object(data_object: &[u8], png: &[u8]) -> ContentFingerprint {
    let mut builder = ContentFingerprint::builder();
    builder.block(0xC000, "DataObject", data_object);
    builder.block(49161, "PNG", png);
    builder.finish()
}

/// A fingerprint folded from every Representation of `bundle`, as a capture of
/// that bundle would fold it.
fn fingerprint_of(bundle: &Bundle) -> ContentFingerprint {
    let mut builder = ContentFingerprint::builder();
    for representation in bundle.iter() {
        match representation.bytes() {
            Some(bytes) => {
                builder.block(representation.format_id(), representation.label(), bytes);
            }
            None => {
                builder.unread(
                    representation.format_id(),
                    representation.label(),
                    representation.size(),
                );
            }
        }
    }
    builder.finish()
}

/// Captured content whose fingerprint folds `bundle`.
fn captured(
    display_text: &str,
    kind: Kind,
    bundle: Bundle,
    file_count: Option<usize>,
) -> CapturedContent {
    let fingerprint = fingerprint_of(&bundle);
    CapturedContent::new(display_text, kind, bundle, file_count, fingerprint)
}

/// Captures `content` and returns its Entry, so the delegating predicate can be
/// compared with the content it derives from.
fn entry_of(content: CapturedContent) -> Entry {
    let mut picker = Picker::new(&Settings::default());
    picker.capture(Capture::from_content(content, at(1)));
    picker
        .results()
        .next()
        .expect("the captured entry")
        .entry()
        .clone()
}

#[test]
fn representation_exposes_its_recorded_format() {
    let bytes: Arc<[u8]> = Arc::from(&[1u8, 2, 3][..]);
    let representation =
        Representation::new(13, "CF_UNICODETEXT", Some(3), Some(Arc::clone(&bytes)));

    assert_eq!(representation.format_id(), 13);
    assert_eq!(representation.label(), "CF_UNICODETEXT");
    assert_eq!(representation.size(), Some(3));
}

#[test]
fn a_retained_representation_shares_its_byte_block() {
    let bytes: Arc<[u8]> = Arc::from(&[1u8, 2, 3][..]);
    let representation =
        Representation::new(13, "CF_UNICODETEXT", Some(3), Some(Arc::clone(&bytes)));

    assert!(representation.is_retained());
    let retained = representation.bytes().expect("retained bytes");
    assert!(Arc::ptr_eq(retained, &bytes));
}

#[test]
fn a_representation_without_bytes_is_not_retained() {
    let representation = Representation::new(2, "CF_BITMAP", Some(64), None);

    assert_eq!(representation.size(), Some(64));
    assert!(!representation.is_retained());
    assert!(representation.bytes().is_none());
}

#[test]
fn an_empty_byte_block_is_never_stored() {
    let representation = Representation::new(1, "Empty", Some(0), Some(Arc::from(&[][..])));

    assert!(!representation.is_retained());
    assert!(representation.bytes().is_none());
}

#[test]
fn a_representation_with_an_unknown_size_reports_none() {
    let representation = Representation::new(15, "CF_HDROP", None, None);

    assert_eq!(representation.size(), None);
}

#[test]
fn representations_compare_by_their_recorded_content() {
    let bytes: Arc<[u8]> = Arc::from(&[1u8, 2, 3][..]);
    let same = Representation::new(12, "HTML Format", Some(3), Some(Arc::clone(&bytes)));
    let other_format = Representation::new(3, "HTML Format", Some(3), Some(Arc::clone(&bytes)));

    assert_eq!(
        Representation::new(12, "HTML Format", Some(3), Some(Arc::clone(&bytes))),
        same
    );
    assert_ne!(other_format, same);
}

#[test]
fn bundle_keeps_its_representations_in_recorded_order() {
    let bundle = Bundle::new(vec![plain(1, "CF_TEXT"), plain(13, "CF_UNICODETEXT")]);

    assert_eq!(bundle.len(), 2);
    assert!(!bundle.is_empty());
    let labels: Vec<&str> = bundle.iter().map(Representation::label).collect();
    assert_eq!(labels, ["CF_TEXT", "CF_UNICODETEXT"]);
    assert_eq!(
        bundle.get(1).map(Representation::label),
        Some("CF_UNICODETEXT")
    );
    assert!(bundle.get(2).is_none());
}

#[test]
fn an_empty_bundle_holds_nothing() {
    let bundle = Bundle::default();

    assert_eq!(bundle.len(), 0);
    assert!(bundle.is_empty());
    assert_eq!(bundle.iter().count(), 0);
    assert!(bundle.get(0).is_none());
}

#[test]
fn a_bundle_from_a_vec_equals_the_same_recorded_order() {
    let recorded = vec![
        plain(2, "CF_BITMAP"),
        plain(15, "CF_HDROP"),
        plain(1, "CF_TEXT"),
    ];
    let from_vec: Bundle = recorded.clone().into();
    let format_ids: Vec<u32> = from_vec.iter().map(Representation::format_id).collect();

    assert_eq!(format_ids, [2, 15, 1]);
    assert_eq!(from_vec, Bundle::new(recorded));
}

#[test]
fn equal_read_blocks_fingerprint_equally() {
    assert_eq!(
        fingerprint_of_blocks(&[(13, &[1, 2, 3])]),
        fingerprint_of_blocks(&[(13, &[1, 2, 3])])
    );
}

#[test]
fn read_blocks_with_a_different_id_or_bytes_differ() {
    let recorded = fingerprint_of_blocks(&[(13, &[1, 2, 3])]);

    assert_ne!(recorded, fingerprint_of_blocks(&[(12, &[1, 2, 3])]));
    assert_ne!(recorded, fingerprint_of_blocks(&[(13, &[1, 2, 4])]));
    assert_ne!(recorded, fingerprint_of_blocks(&[(13, &[1, 2])]));
}

#[test]
fn the_bitmap_and_dib_recorded_in_either_order_fingerprint_equally() {
    let bitmap = [0x42u8; 4];
    let dib = [0x44u8; 8];

    assert_eq!(
        fingerprint_of_blocks(&[(2, &bitmap), (8, &dib)]),
        fingerprint_of_blocks(&[(8, &dib), (2, &bitmap)])
    );
}

#[test]
fn read_and_unread_blocks_recorded_in_either_order_fingerprint_equally() {
    let mut bitmap_first = ContentFingerprint::builder();
    bitmap_first.unread(2, "CF_BITMAP", Some(64));
    bitmap_first.block(13, "CF_UNICODETEXT", &[1, 2, 3]);

    let mut dib_first = ContentFingerprint::builder();
    dib_first.block(13, "CF_UNICODETEXT", &[1, 2, 3]);
    dib_first.unread(2, "CF_BITMAP", Some(64));

    assert_eq!(bitmap_first.finish(), dib_first.finish());
}

#[test]
fn blocks_with_the_same_format_id_keep_their_recorded_order() {
    assert_ne!(
        fingerprint_of_blocks(&[(7, &[1]), (7, &[2])]),
        fingerprint_of_blocks(&[(7, &[2]), (7, &[1])])
    );
}

#[test]
fn block_payloads_are_length_prefixed_so_a_split_cannot_collide() {
    assert_ne!(
        fingerprint_of_blocks(&[(1, &[2, 3, 4, 0, 0, 0])]),
        fingerprint_of_blocks(&[(1, &[2, 3]), (4, &[])])
    );
}

#[test]
fn equal_unread_blocks_fingerprint_equally() {
    assert_eq!(
        fingerprint_of_unread(3, Some(64)),
        fingerprint_of_unread(3, Some(64))
    );
}

#[test]
fn unread_blocks_with_a_different_id_or_size_differ() {
    let recorded = fingerprint_of_unread(3, Some(64));

    assert_ne!(recorded, fingerprint_of_unread(4, Some(64)));
    assert_ne!(recorded, fingerprint_of_unread(3, Some(65)));
}

#[test]
fn an_unknown_unread_size_differs_from_a_known_one() {
    assert_ne!(
        fingerprint_of_unread(3, None),
        fingerprint_of_unread(3, Some(0))
    );
}

#[test]
fn a_read_block_differs_from_an_unread_block_of_the_same_id_and_size() {
    assert_ne!(
        fingerprint_of_blocks(&[(13, &[0, 0, 0, 0])]),
        fingerprint_of_unread(13, Some(4))
    );
}

#[test]
fn equal_display_text_fingerprints_equally() {
    assert_eq!(
        ContentFingerprint::of_display_text("alpha"),
        ContentFingerprint::of_display_text("alpha")
    );
}

#[test]
fn different_display_text_fingerprints_differently() {
    assert_ne!(
        ContentFingerprint::of_display_text("alpha"),
        ContentFingerprint::of_display_text("alpha ")
    );
}

#[test]
fn a_display_text_fingerprint_differs_from_a_block_or_unread_fold() {
    assert_ne!(
        ContentFingerprint::of_display_text(""),
        fingerprint_of_blocks(&[(0, &[])])
    );
    assert_ne!(
        ContentFingerprint::of_display_text("alpha"),
        fingerprint_of_blocks(&[(0, &[97, 108, 112, 104, 97])])
    );
    assert_ne!(
        ContentFingerprint::of_display_text("alpha"),
        fingerprint_of_unread(0, None)
    );
}

#[test]
fn a_dataobject_block_beside_content_does_not_change_the_fingerprint() {
    let png = [0x89u8, 0x50, 0x4E, 0x47];

    assert_eq!(
        fingerprint_with_data_object(&[1, 2, 3, 4, 5, 6, 7, 8], &png),
        fingerprint_with_data_object(&[8, 7, 6, 5, 4, 3, 2, 1], &png)
    );
    assert_ne!(
        fingerprint_with_data_object(&[1, 2, 3, 4, 5, 6, 7, 8], &png),
        fingerprint_with_data_object(&[1, 2, 3, 4, 5, 6, 7, 8], &[0x89, 0x50, 0x4E, 0x48])
    );
}

#[test]
fn a_dataobject_only_fingerprint_keeps_its_bytes() {
    let mut first = ContentFingerprint::builder();
    first.block(0xC000, "DataObject", &[1, 2, 3, 4, 5, 6, 7, 8]);

    let mut second = ContentFingerprint::builder();
    second.block(0xC000, "DataObject", &[8, 7, 6, 5, 4, 3, 2, 1]);

    assert_ne!(first.finish(), second.finish());
}

#[test]
fn the_dataobject_label_matches_case_insensitively() {
    let png = [0x89u8, 0x50, 0x4E, 0x47];

    for label in ["dataobject", "DATAOBJECT", "dAtAoBjEcT"] {
        let mut builder = ContentFingerprint::builder();
        builder.block(0xC000, label, &[1, 2, 3, 4, 5, 6, 7, 8]);
        builder.block(49161, "PNG", &png);

        assert_eq!(
            builder.finish(),
            fingerprint_with_data_object(&[1, 2, 3, 4, 5, 6, 7, 8], &png),
            "label {label:?}"
        );
    }
}

#[test]
fn the_dataobject_reference_is_matched_by_label_not_format_id() {
    let png = [0x89u8, 0x50, 0x4E, 0x47];

    // The same DataObject label is ignored under whatever registered id the
    // source session assigned it.
    let mut unusual_id = ContentFingerprint::builder();
    unusual_id.block(0x1234, "DataObject", &[1, 2, 3, 4, 5, 6, 7, 8]);
    unusual_id.block(49161, "PNG", &png);
    assert_eq!(
        unusual_id.finish(),
        fingerprint_with_data_object(&[1, 2, 3, 4, 5, 6, 7, 8], &png)
    );

    // A non-reference label under the id the other fixtures use is content, so
    // its bytes still count.
    let mut at_the_fixture_id = ContentFingerprint::builder();
    at_the_fixture_id.block(0xC000, "PNG", &[1, 2, 3, 4]);
    at_the_fixture_id.block(49161, "PNG", &png);
    let mut changed = ContentFingerprint::builder();
    changed.block(0xC000, "PNG", &[8, 7, 6, 5]);
    changed.block(49161, "PNG", &png);

    assert_ne!(at_the_fixture_id.finish(), changed.finish());
}

#[test]
fn an_unread_dataobject_beside_content_does_not_change_the_fingerprint() {
    let png = [0x89u8, 0x50, 0x4E, 0x47];

    let mut sized = ContentFingerprint::builder();
    sized.unread(0xC000, "DataObject", Some(8));
    sized.block(49161, "PNG", &png);
    let sized = sized.finish();

    let mut other_size = ContentFingerprint::builder();
    other_size.unread(0xC000, "dataobject", Some(16));
    other_size.block(49161, "PNG", &png);

    let mut unknown_size = ContentFingerprint::builder();
    unknown_size.unread(0xC000, "DATAOBJECT", None);
    unknown_size.block(49161, "PNG", &png);

    assert_eq!(sized, other_size.finish());
    assert_eq!(sized, unknown_size.finish());
}

#[test]
fn captured_content_exposes_its_display_text_and_kind() {
    let content = captured("alpha\nbeta", Kind::Text, Bundle::default(), None);

    assert_eq!(content.display_text(), "alpha\nbeta");
    assert_eq!(content.kind(), Kind::Text);
    assert!(content.bundle().is_empty());
    assert_eq!(content.file_count(), None);
    assert_eq!(content.format_count(), 0);
}

#[test]
fn text_content_holds_plain_text_with_no_bundle() {
    let content = CapturedContent::text("alpha\nbeta");

    assert_eq!(content.display_text(), "alpha\nbeta");
    assert_eq!(content.kind(), Kind::Text);
    assert!(content.bundle().is_empty());
    assert_eq!(content.file_count(), None);
    assert_eq!(content.format_count(), 0);
    assert_eq!(
        content.fingerprint(),
        ContentFingerprint::of_display_text("alpha\nbeta")
    );
}

#[test]
fn captured_content_counts_every_recorded_representation() {
    let content = captured(
        "CF_BITMAP · PNG",
        Kind::Image,
        Bundle::new(vec![
            plain(2, "CF_BITMAP"),
            Representation::new(49161, "PNG", None, None),
        ]),
        Some(3),
    );

    assert_eq!(content.kind(), Kind::Image);
    assert_eq!(content.bundle().len(), 2);
    assert_eq!(content.format_count(), 2);
    assert_eq!(content.file_count(), Some(3));
}

#[test]
fn kind_names_five_distinct_classifications() {
    let kinds = [
        Kind::Text,
        Kind::RichText,
        Kind::Image,
        Kind::Files,
        Kind::Other,
    ];

    for (index, left) in kinds.iter().enumerate() {
        for right in &kinds[index + 1..] {
            assert_ne!(left, right);
        }
    }
}

fn at(seconds: u64) -> RecencyTime {
    RecencyTime::new(Duration::from_secs(seconds))
}

fn image_content() -> CapturedContent {
    captured(
        "Image · 4×3 · PNG",
        Kind::Image,
        Bundle::new(vec![Representation::new(49161, "PNG", None, None)]),
        None,
    )
}

#[test]
fn a_text_capture_holds_text_content_with_no_bundle() {
    let capture = Capture::new("alpha", at(1));

    assert_eq!(capture.content().display_text(), "alpha");
    assert_eq!(capture.content().kind(), Kind::Text);
    assert!(capture.content().bundle().is_empty());
    assert_eq!(capture.content().file_count(), None);
    assert_eq!(capture.content().format_count(), 0);
    assert_eq!(capture.recency(), at(1));
}

#[test]
fn a_capture_carries_content_and_gives_it_up_on_request() {
    let content = image_content();
    let capture = Capture::from_content(content.clone(), at(2));

    assert_eq!(capture.content(), &content);
    assert_eq!(capture.into_content(), content);
}

#[test]
fn an_entry_delegates_its_content_accessors_to_the_capture() {
    let content = captured(
        "Files · a.txt\nb.txt",
        Kind::Files,
        Bundle::new(vec![plain(15, "CF_HDROP"), plain(1, "CF_TEXT")]),
        Some(2),
    );
    let mut picker = Picker::new(&Settings::default());
    picker.capture(Capture::from_content(content.clone(), at(1)));

    let entry = picker.results().next().expect("the captured entry").entry();
    assert_eq!(entry.display_text(), "Files · a.txt\nb.txt");
    assert_eq!(entry.kind(), Kind::Files);
    assert_eq!(entry.bundle(), content.bundle());
    assert_eq!(entry.file_count(), Some(2));
    assert_eq!(entry.format_count(), 2);
    assert_eq!(entry.fingerprint(), content.fingerprint());
    assert_eq!(entry.line_count(), 2);
    // 20 bytes of Display text ("Files · " 9 + "a.txt" 5 + the break 1 +
    // "b.txt" 5), a CF_HDROP label (8) with its 3 retained bytes, and a
    // CF_TEXT label (7) with its 3 retained bytes: 20 + 11 + 10 = 41.
    assert_eq!(entry.byte_len(), 41);
}

#[test]
fn an_entry_keeps_its_char_and_line_counts_from_the_display_text() {
    let content = captured("a\r\nb", Kind::Text, Bundle::default(), None);
    let mut picker = Picker::new(&Settings::default());
    picker.capture(Capture::from_content(content, at(1)));

    let entry = picker.results().next().expect("the captured entry").entry();
    assert_eq!(entry.char_count(), 3);
    assert_eq!(entry.line_count(), 2);
    assert_eq!(entry.byte_len(), 4);
}

#[test]
fn a_files_entry_is_found_by_a_path_and_by_its_singular_or_plural_prefix() {
    let single = captured(
        "File · C:\\single.txt",
        Kind::Files,
        Bundle::new(vec![plain(15, "CF_HDROP")]),
        Some(1),
    );
    let multiple = captured(
        "Files · C:\\a.txt\nC:\\b.txt",
        Kind::Files,
        Bundle::new(vec![plain(15, "CF_HDROP")]),
        Some(2),
    );

    for (content, query) in [
        (single.clone(), "C:\\single.txt"),
        (single, "File"),
        (multiple.clone(), "C:\\a.txt"),
        (multiple.clone(), "File"),
        (multiple, "Files"),
    ] {
        let display = content.display_text().to_owned();
        let mut picker = Picker::new(&Settings::default());
        picker.capture(Capture::from_content(content, at(1)));
        picker.set_query(query);

        assert_eq!(
            picker.results().count(),
            1,
            "the {display:?} entry is not found by {query:?}"
        );
    }
}

#[test]
fn byte_len_counts_display_text_retained_bytes_and_every_label() {
    let bundle = Bundle::new(vec![
        retained(49161, "PNG", &[9u8, 8, 7]),
        unretained(2, "CF_BITMAP"),
    ]);
    let entry = entry_of(captured("PNG · CF_BITMAP", Kind::Image, bundle, None));

    assert_eq!(entry.byte_len(), 31);
}

#[test]
fn byte_len_charges_a_files_prefix_and_line_break_to_the_display_text() {
    const DISPLAY: &str = "Files · /tmp/a.txt\n/tmp/b.txt";
    // The literal is 30 bytes: "Files · " 9 ("Files" 5, space 1, "·" 2,
    // space 1), the first path 10, the break 1 and the second path 10.
    assert_eq!(DISPLAY.len(), 30);
    let bundle = Bundle::new(vec![retained(15, "CF_HDROP", &[0u8; 24])]);
    let entry = entry_of(captured(DISPLAY, Kind::Files, bundle, Some(2)));

    // 30 bytes of Display text, then the CF_HDROP label (8) and its 24
    // retained bytes: 30 + 8 + 24 = 62.
    assert_eq!(entry.byte_len(), 62);
}

#[test]
fn a_dropped_representation_contributes_its_label_but_not_its_bytes() {
    let dropped = Representation::new(49161, "PNG", Some(4_096), None);
    let entry = entry_of(captured(
        "PNG",
        Kind::Image,
        Bundle::new(vec![dropped]),
        None,
    ));

    assert_eq!(entry.byte_len(), 6);
}

#[test]
fn a_matching_fingerprint_collapses_the_head() {
    let bundle = Bundle::new(vec![retained(49161, "PNG", &[9u8, 8, 7])]);
    let mut picker = Picker::new(&Settings::default());
    picker.capture(Capture::from_content(
        captured("Image · 4×3 · PNG", Kind::Image, bundle.clone(), None),
        at(1),
    ));
    picker.capture(Capture::from_content(
        captured("Image · 4×3 · PNG (again)", Kind::Image, bundle, None),
        at(2),
    ));

    assert_eq!(picker.results().count(), 1);
    let entry = picker.results().next().expect("the captured entry").entry();
    assert_eq!(entry.display_text(), "Image · 4×3 · PNG");
    assert_eq!(entry.recency(), at(1));
}

#[test]
fn the_same_display_text_with_a_different_bundle_does_not_collapse() {
    let mut picker = Picker::new(&Settings::default());
    picker.capture(Capture::from_content(
        captured(
            "Image · 4×3 · PNG",
            Kind::Image,
            Bundle::new(vec![retained(49161, "PNG", &[9u8, 8, 7])]),
            None,
        ),
        at(1),
    ));
    picker.capture(Capture::from_content(
        captured(
            "Image · 4×3 · PNG",
            Kind::Image,
            Bundle::new(vec![retained(49161, "PNG", &[1u8, 2, 3])]),
            None,
        ),
        at(2),
    ));

    assert_eq!(picker.results().count(), 2);
    let texts: Vec<&str> = picker
        .results()
        .map(|result| result.display_text())
        .collect();
    assert_eq!(texts, ["Image · 4×3 · PNG", "Image · 4×3 · PNG"]);
}

#[test]
fn a_head_duplicate_whose_representations_arrive_reordered_collapses() {
    let bitmap = retained(2, "CF_BITMAP", &[0x42u8; 4]);
    let dib = retained(8, "CF_DIB", &[0x44u8; 8]);
    let mut picker = Picker::new(&Settings::default());
    picker.capture(Capture::from_content(
        captured(
            "Image · CF_DIB · CF_BITMAP",
            Kind::Image,
            Bundle::new(vec![bitmap.clone(), dib.clone()]),
            None,
        ),
        at(1),
    ));
    picker.capture(Capture::from_content(
        captured(
            "Image · CF_DIB · CF_BITMAP",
            Kind::Image,
            Bundle::new(vec![dib, bitmap]),
            None,
        ),
        at(2),
    ));

    assert_eq!(picker.results().count(), 1);
    let entry = picker.results().next().expect("the captured entry").entry();
    assert_eq!(entry.recency(), at(1));
}

#[test]
fn a_marker_only_entry_is_view_only() {
    let content = captured(
        "CanIncludeInClipboardHistory",
        Kind::Other,
        Bundle::new(vec![retained(
            0xC0DE,
            "CanIncludeInClipboardHistory",
            &[0u8, 0, 0, 0],
        )]),
        None,
    );

    assert!(!content.is_restorable());
    assert!(!entry_of(content).is_restorable());
}

#[test]
fn a_cf_locale_only_entry_is_view_only() {
    let content = captured(
        "CF_LOCALE",
        Kind::Other,
        Bundle::new(vec![retained(0x0010, "CF_LOCALE", &[0u8, 0, 0, 0])]),
        None,
    );

    assert!(!content.is_restorable());
    assert!(!entry_of(content).is_restorable());
}

#[test]
fn an_entry_whose_only_non_marker_format_has_no_bytes_is_view_only() {
    let content = captured(
        "CF_BITMAP",
        Kind::Other,
        Bundle::new(vec![unretained(2, "CF_BITMAP")]),
        None,
    );

    assert!(!content.is_restorable());
    assert!(!entry_of(content).is_restorable());
}

#[test]
fn a_real_representation_mixed_with_a_marker_is_restorable() {
    let content = captured(
        "PNG · CanIncludeInClipboardHistory",
        Kind::Image,
        Bundle::new(vec![
            retained(49161, "PNG", &[9u8, 8, 7]),
            retained(0xC0DE, "CanIncludeInClipboardHistory", &[0u8, 0, 0, 0]),
        ]),
        None,
    );

    assert!(content.is_restorable());
    assert!(entry_of(content).is_restorable());
}

#[test]
fn a_real_representation_mixed_with_cf_locale_is_restorable() {
    let content = captured(
        "CF_UNICODETEXT · CF_LOCALE",
        Kind::RichText,
        Bundle::new(vec![
            retained(13, "CF_UNICODETEXT", &[1u8, 2, 3]),
            retained(0x0010, "CF_LOCALE", &[0u8, 0, 0, 0]),
        ]),
        None,
    );

    assert!(content.is_restorable());
    assert!(entry_of(content).is_restorable());
}

#[test]
fn a_kind_text_entry_with_an_empty_bundle_is_restorable() {
    let content = captured("alpha", Kind::Text, Bundle::default(), None);

    assert!(content.bundle().is_empty());
    assert!(content.is_restorable());
    assert!(entry_of(content).is_restorable());
}

#[test]
fn marker_names_match_case_insensitively() {
    for label in [
        "ExcludeClipboardContentFromMonitorProcessing",
        "CLIPBOARD VIEWER IGNORE",
        "canincludeinclipboardhistory",
    ] {
        let content = captured(
            label,
            Kind::Other,
            Bundle::new(vec![retained(0xC0DE, label, &[1u8, 2, 3])]),
            None,
        );

        assert!(!content.is_restorable(), "{label} is a marker");
        assert!(!entry_of(content).is_restorable(), "{label} is a marker");
    }
}

#[test]
fn the_real_case_marker_names_are_view_only() {
    for label in [
        "ExcludeClipboardContentFromMonitorProcessing",
        "Clipboard Viewer Ignore",
        "CanIncludeInClipboardHistory",
    ] {
        let content = captured(
            label,
            Kind::Other,
            Bundle::new(vec![retained(0xC0DE, label, &[1u8, 2, 3])]),
            None,
        );

        assert!(!content.is_restorable(), "{label} is a marker");
    }
}

#[test]
fn cf_locale_matches_case_insensitively() {
    let content = captured(
        "cf_locale",
        Kind::Other,
        Bundle::new(vec![retained(0x0010, "cf_locale", &[1u8, 2, 3])]),
        None,
    );

    assert!(!content.is_restorable());
}

#[test]
fn entry_and_content_restorability_agree_for_the_same_content() {
    let cases = [
        (
            "restorable real format",
            captured(
                "PNG",
                Kind::Image,
                Bundle::new(vec![retained(49161, "PNG", &[9u8, 8, 7])]),
                None,
            ),
        ),
        (
            "marker only",
            captured(
                "CanIncludeInClipboardHistory",
                Kind::Other,
                Bundle::new(vec![retained(
                    0xC0DE,
                    "CanIncludeInClipboardHistory",
                    &[0u8, 0, 0, 0],
                )]),
                None,
            ),
        ),
        (
            "CF_LOCALE only",
            captured(
                "CF_LOCALE",
                Kind::Other,
                Bundle::new(vec![retained(0x0010, "CF_LOCALE", &[0u8, 0, 0, 0])]),
                None,
            ),
        ),
        (
            "no bytes only",
            captured(
                "CF_BITMAP",
                Kind::Other,
                Bundle::new(vec![unretained(2, "CF_BITMAP")]),
                None,
            ),
        ),
        (
            "Kind Text with an empty bundle",
            captured("alpha", Kind::Text, Bundle::default(), None),
        ),
    ];

    for (case, content) in cases {
        let expected = content.is_restorable();
        assert_eq!(entry_of(content).is_restorable(), expected, "{case}");
    }
}

#[test]
fn a_promotion_carries_the_bundle_without_copying_its_bytes() {
    let bytes: Arc<[u8]> = Arc::from(&[7u8, 8, 9][..]);
    let content = captured(
        "Report",
        Kind::Other,
        Bundle::new(vec![Representation::new(
            0x0110,
            "Custom Format",
            Some(3),
            Some(Arc::clone(&bytes)),
        )]),
        None,
    );
    let mut picker = Picker::new(&Settings::default());
    picker.capture(Capture::from_content(content, at(1)));

    let request = picker.request_selection().expect("a highlighted entry");
    let promotion = picker
        .complete_selection(&request, RestoreOutcome::Accepted, at(2))
        .expect("a highlighted entry");

    assert_eq!(promotion.recency(), at(2));
    assert_eq!(promotion.content().kind(), Kind::Other);
    let retained = promotion
        .content()
        .bundle()
        .get(0)
        .expect("the recorded representation")
        .bytes()
        .expect("retained bytes");
    assert!(Arc::ptr_eq(retained, &bytes));

    let promoted = promotion.into_content();
    let retained = promoted
        .bundle()
        .get(0)
        .expect("the recorded representation")
        .bytes()
        .expect("retained bytes");
    assert!(Arc::ptr_eq(retained, &bytes));
}
