use std::sync::Arc;
use std::time::Duration;

use rappel_core::{
    Bundle, Capture, CapturedContent, ContentFingerprint, Entry, FormatRole, Kind, Picker,
    RecencyTime, Representation, RestoreOutcome, Settings,
};

fn plain(format_id: u32, label: &str) -> Representation {
    Representation::with_role(
        format_id,
        label,
        Some(3),
        Some(Arc::from(&[1u8, 2, 3][..])),
        FormatRole::Content,
    )
}

/// A retained block carrying `bytes`, named by `label`.
fn retained(format_id: u32, label: &str, bytes: &[u8]) -> Representation {
    Representation::with_role(
        format_id,
        label,
        Some(bytes.len() as u64),
        Some(Arc::from(bytes)),
        FormatRole::Content,
    )
}

/// A format observed on the clipboard whose bytes Rappel did not keep.
fn unretained(format_id: u32, label: &str) -> Representation {
    Representation::with_role(format_id, label, Some(64), None, FormatRole::Content)
}

/// A retained block carrying `bytes`, named by `label`, with an explicit role.
fn retained_as(format_id: u32, label: &str, bytes: &[u8], role: FormatRole) -> Representation {
    Representation::with_role(
        format_id,
        label,
        Some(bytes.len() as u64),
        Some(Arc::from(bytes)),
        role,
    )
}

/// A fingerprint built from the given read blocks, none of them a process-local
/// reference.
fn fingerprint_of_blocks(blocks: &[(u32, &[u8])]) -> ContentFingerprint {
    let mut builder = ContentFingerprint::builder();
    for (format_id, bytes) in blocks {
        builder.block(*format_id, bytes);
    }
    builder.finish()
}

/// A fingerprint folding one unread block's format id and reported size.
fn fingerprint_of_unread(format_id: u32, size: Option<u64>) -> ContentFingerprint {
    let mut builder = ContentFingerprint::builder();
    builder.unread(format_id, size);
    builder.finish()
}

/// A fingerprint folding one process-local reference beside one `PNG` block.
fn fingerprint_with_reference(reference: &[u8], png: &[u8]) -> ContentFingerprint {
    let mut builder = ContentFingerprint::builder();
    builder.block_reference(0xC000, reference);
    builder.block(49161, png);
    builder.finish()
}

/// A fingerprint folded from every Representation of `bundle`, as a capture of
/// that bundle would fold it.
fn fingerprint_of(bundle: &Bundle) -> ContentFingerprint {
    let mut builder = ContentFingerprint::builder();
    for representation in bundle.iter() {
        match (
            representation.bytes(),
            representation.is_process_local_reference(),
        ) {
            (Some(bytes), true) => {
                builder.block_reference(representation.format_id(), bytes);
            }
            (Some(bytes), false) => {
                builder.block(representation.format_id(), bytes);
            }
            (None, true) => {
                builder.unread_reference(representation.format_id(), representation.size());
            }
            (None, false) => {
                builder.unread(representation.format_id(), representation.size());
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
    let representation = Representation::with_role(
        13,
        "CF_UNICODETEXT",
        Some(3),
        Some(Arc::clone(&bytes)),
        FormatRole::Content,
    );

    assert_eq!(representation.format_id(), 13);
    assert_eq!(representation.label(), "CF_UNICODETEXT");
    assert_eq!(representation.size(), Some(3));
}

#[test]
fn a_representation_exposes_its_role_and_process_local_property() {
    let content_role = retained(13, "CF_UNICODETEXT", &[1u8, 2, 3]);
    assert_eq!(content_role.role(), FormatRole::Content);
    assert!(!content_role.is_process_local_reference());

    for role in [
        FormatRole::Content,
        FormatRole::Marker,
        FormatRole::Context,
        FormatRole::Denied,
    ] {
        let representation = retained_as(13, "CF_UNICODETEXT", &[1u8, 2, 3], role);
        assert_eq!(representation.role(), role);
        assert!(!representation.is_process_local_reference());
    }
}

#[test]
fn marking_a_process_local_reference_leaves_the_role_unchanged() {
    for role in [
        FormatRole::Content,
        FormatRole::Marker,
        FormatRole::Context,
        FormatRole::Denied,
    ] {
        let representation =
            retained_as(0xC000, "DataObject", &[1u8, 2, 3], role).with_process_local_reference();
        assert_eq!(representation.role(), role);
        assert!(representation.is_process_local_reference());
    }
}

#[test]
fn with_role_still_drops_an_empty_byte_block() {
    let representation = Representation::with_role(
        1,
        "Empty",
        Some(0),
        Some(Arc::from(&[][..])),
        FormatRole::Marker,
    );

    assert_eq!(representation.role(), FormatRole::Marker);
    assert!(!representation.is_retained());
    assert!(representation.bytes().is_none());
}

#[test]
fn a_retained_representation_shares_its_byte_block() {
    let bytes: Arc<[u8]> = Arc::from(&[1u8, 2, 3][..]);
    let representation = Representation::with_role(
        13,
        "CF_UNICODETEXT",
        Some(3),
        Some(Arc::clone(&bytes)),
        FormatRole::Content,
    );

    assert!(representation.is_retained());
    let retained = representation.bytes().expect("retained bytes");
    assert!(Arc::ptr_eq(retained, &bytes));
}

#[test]
fn a_representation_without_bytes_is_not_retained() {
    let representation =
        Representation::with_role(2, "CF_BITMAP", Some(64), None, FormatRole::Content);

    assert_eq!(representation.size(), Some(64));
    assert!(!representation.is_retained());
    assert!(representation.bytes().is_none());
}

#[test]
fn an_empty_byte_block_is_never_stored() {
    let representation = Representation::with_role(
        1,
        "Empty",
        Some(0),
        Some(Arc::from(&[][..])),
        FormatRole::Content,
    );

    assert!(!representation.is_retained());
    assert!(representation.bytes().is_none());
}

#[test]
fn a_representation_with_an_unknown_size_reports_none() {
    let representation = Representation::with_role(15, "CF_HDROP", None, None, FormatRole::Content);

    assert_eq!(representation.size(), None);
}

#[test]
fn representations_compare_by_their_recorded_content() {
    let bytes: Arc<[u8]> = Arc::from(&[1u8, 2, 3][..]);
    let same = Representation::with_role(
        12,
        "HTML Format",
        Some(3),
        Some(Arc::clone(&bytes)),
        FormatRole::Content,
    );
    let other_format = Representation::with_role(
        3,
        "HTML Format",
        Some(3),
        Some(Arc::clone(&bytes)),
        FormatRole::Content,
    );

    assert_eq!(
        Representation::with_role(
            12,
            "HTML Format",
            Some(3),
            Some(Arc::clone(&bytes)),
            FormatRole::Content
        ),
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
    bitmap_first.unread(2, Some(64));
    bitmap_first.block(13, &[1, 2, 3]);

    let mut dib_first = ContentFingerprint::builder();
    dib_first.block(13, &[1, 2, 3]);
    dib_first.unread(2, Some(64));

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
fn a_process_local_reference_beside_content_does_not_change_the_fingerprint() {
    let png = [0x89u8, 0x50, 0x4E, 0x47];

    assert_eq!(
        fingerprint_with_reference(&[1, 2, 3, 4, 5, 6, 7, 8], &png),
        fingerprint_with_reference(&[8, 7, 6, 5, 4, 3, 2, 1], &png)
    );
    assert_ne!(
        fingerprint_with_reference(&[1, 2, 3, 4, 5, 6, 7, 8], &png),
        fingerprint_with_reference(&[1, 2, 3, 4, 5, 6, 7, 8], &[0x89, 0x50, 0x4E, 0x48])
    );
}

#[test]
fn a_reference_only_fingerprint_keeps_its_bytes() {
    let mut first = ContentFingerprint::builder();
    first.block_reference(0xC000, &[1, 2, 3, 4, 5, 6, 7, 8]);

    let mut second = ContentFingerprint::builder();
    second.block_reference(0xC000, &[8, 7, 6, 5, 4, 3, 2, 1]);

    assert_ne!(first.finish(), second.finish());
}

#[test]
fn multiple_reference_only_components_are_excluded_when_not_sole() {
    let mut first = ContentFingerprint::builder();
    first.block_reference(0xC000, &[1, 2, 3, 4]);
    first.block_reference(0xC001, &[5, 6, 7, 8]);

    let mut second = ContentFingerprint::builder();
    second.block_reference(0xC000, &[1, 2, 3, 4]);
    second.block_reference(0xC001, &[5, 6, 7, 9]);

    let mut single_reference = ContentFingerprint::builder();
    single_reference.block_reference(0xC000, &[1, 2, 3, 4]);

    let first = first.finish();
    assert_eq!(first, second.finish());
    assert_ne!(first, single_reference.finish());
}

#[test]
fn a_process_local_reference_is_declared_explicitly_not_by_format_id() {
    let png = [0x89u8, 0x50, 0x4E, 0x47];

    // A declared reference is ignored under whatever registered id the source
    // session assigned it.
    let mut unusual_id = ContentFingerprint::builder();
    unusual_id.block_reference(0x1234, &[1, 2, 3, 4, 5, 6, 7, 8]);
    unusual_id.block(49161, &png);
    assert_eq!(
        unusual_id.finish(),
        fingerprint_with_reference(&[1, 2, 3, 4, 5, 6, 7, 8], &png)
    );

    // An ordinary block under the id the reference fixtures use is content, so
    // its bytes still count.
    let mut at_the_fixture_id = ContentFingerprint::builder();
    at_the_fixture_id.block(0xC000, &[1, 2, 3, 4]);
    at_the_fixture_id.block(49161, &png);
    let mut changed = ContentFingerprint::builder();
    changed.block(0xC000, &[8, 7, 6, 5]);
    changed.block(49161, &png);

    assert_ne!(at_the_fixture_id.finish(), changed.finish());
}

#[test]
fn an_unread_reference_beside_content_does_not_change_the_fingerprint() {
    let png = [0x89u8, 0x50, 0x4E, 0x47];

    let mut sized = ContentFingerprint::builder();
    sized.unread_reference(0xC000, Some(8));
    sized.block(49161, &png);
    let sized = sized.finish();

    let mut other_size = ContentFingerprint::builder();
    other_size.unread_reference(0xC000, Some(16));
    other_size.block(49161, &png);

    let mut unknown_size = ContentFingerprint::builder();
    unknown_size.unread_reference(0xC000, None);
    unknown_size.block(49161, &png);

    assert_eq!(sized, other_size.finish());
    assert_eq!(sized, unknown_size.finish());
}

#[test]
fn an_unread_reference_alone_keeps_its_identity() {
    let mut first = ContentFingerprint::builder();
    first.unread_reference(0xC000, Some(8));

    let mut second = ContentFingerprint::builder();
    second.unread_reference(0xC000, Some(16));

    assert_ne!(first.finish(), second.finish());
}

#[test]
fn a_label_does_not_change_the_content_fingerprint() {
    let bundle = Bundle::new(vec![
        retained_as(49161, "PNG", &[9u8, 8, 7], FormatRole::Content),
        retained_as(13, "CF_UNICODETEXT", &[1u8, 2, 3], FormatRole::Content),
    ]);
    let identical = Bundle::new(vec![
        retained_as(13, "Different Label", &[1u8, 2, 3], FormatRole::Content),
        retained_as(49161, "Another Label", &[9u8, 8, 7], FormatRole::Content),
    ]);

    assert_eq!(fingerprint_of(&bundle), fingerprint_of(&identical));
}

#[test]
fn a_dataobject_labelled_representation_folds_like_ordinary_content_without_the_property() {
    let png_bundle = Bundle::new(vec![retained(49161, "PNG", &[0x89, 0x50, 0x4E, 0x47])]);
    let with_content = Bundle::new(vec![
        retained(0xC000, "DataObject", &[1, 2, 3, 4]),
        retained(49161, "PNG", &[0x89, 0x50, 0x4E, 0x47]),
    ]);
    let changed = Bundle::new(vec![
        retained(0xC000, "DataObject", &[8, 7, 6, 5]),
        retained(49161, "PNG", &[0x89, 0x50, 0x4E, 0x47]),
    ]);

    assert_ne!(fingerprint_of(&with_content), fingerprint_of(&png_bundle));
    assert_ne!(fingerprint_of(&with_content), fingerprint_of(&changed));
}

#[test]
fn a_process_local_reference_labelled_dataobject_is_excluded_beside_content_and_kept_alone() {
    let png = [0x89u8, 0x50, 0x4E, 0x47];
    let reference = || retained(0xC000, "DataObject", &[1, 2, 3, 4]).with_process_local_reference();
    let beside_content = Bundle::new(vec![reference(), retained(49161, "PNG", &png)]);
    let content_only = Bundle::new(vec![retained(49161, "PNG", &png)]);
    let changed_reference_beside_content = Bundle::new(vec![
        retained(0xC000, "DataObject", &[5, 6, 7, 8]).with_process_local_reference(),
        retained(49161, "PNG", &png),
    ]);
    assert_eq!(
        fingerprint_of(&beside_content),
        fingerprint_of(&content_only)
    );
    assert_eq!(
        fingerprint_of(&beside_content),
        fingerprint_of(&changed_reference_beside_content)
    );

    let reference_only = Bundle::new(vec![reference()]);
    let other_reference_only = Bundle::new(vec![
        retained(0xC000, "DataObject", &[5, 6, 7, 8]).with_process_local_reference(),
    ]);
    assert_ne!(
        fingerprint_of(&reference_only),
        fingerprint_of(&other_reference_only)
    );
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
        "Image: CF_BITMAP",
        Kind::Image,
        Bundle::new(vec![
            plain(2, "CF_BITMAP"),
            Representation::with_role(49161, "PNG", None, None, FormatRole::Content),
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
        "Image: 4×3, PNG",
        Kind::Image,
        Bundle::new(vec![Representation::with_role(
            49161,
            "PNG",
            None,
            None,
            FormatRole::Content,
        )]),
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
        "\u{f4a5} Files:\na.txt\nb.txt",
        Kind::Files,
        Bundle::new(vec![plain(15, "CF_HDROP"), plain(1, "CF_TEXT")]),
        Some(2),
    );
    let mut picker = Picker::new(&Settings::default());
    picker.capture(Capture::from_content(content.clone(), at(1)));

    let entry = picker.results().next().expect("the captured entry").entry();
    assert_eq!(entry.display_text(), "\u{f4a5} Files:\na.txt\nb.txt");
    assert_eq!(entry.kind(), Kind::Files);
    assert_eq!(entry.bundle(), content.bundle());
    assert_eq!(entry.file_count(), Some(2));
    assert_eq!(entry.format_count(), 2);
    assert_eq!(entry.fingerprint(), content.fingerprint());
    assert_eq!(entry.line_count(), 3);
    // 22 bytes of Display text: the 3-byte glyph plus 1-byte space prefix, then
    // "Files:" 6 + the break 1 + "a.txt" 5 + the break 1 + "b.txt" 5, a
    // CF_HDROP label (8) with its 3 retained bytes, and a CF_TEXT label (7)
    // with its 3 retained bytes: 22 + 11 + 10 = 43.
    assert_eq!(entry.byte_len(), 43);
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
        "\u{f4a5} File:\nC:\\single.txt",
        Kind::Files,
        Bundle::new(vec![plain(15, "CF_HDROP")]),
        Some(1),
    );
    let multiple = captured(
        "\u{f4a5} Files:\nC:\\a.txt\nC:\\b.txt",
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
fn an_image_entry_is_found_by_its_header_dimensions_and_format_label() {
    let image = captured(
        "\u{f4e5} Image: 800×600, PNG",
        Kind::Image,
        Bundle::new(vec![retained(49161, "PNG", &[9u8, 8, 7])]),
        None,
    );

    for query in ["Image", "800×600", "PNG"] {
        let mut picker = Picker::new(&Settings::default());
        picker.capture(Capture::from_content(image.clone(), at(1)));
        picker.set_query(query);

        assert_eq!(
            picker.results().count(),
            1,
            "the image entry is not found by {query:?}"
        );
    }
}

#[test]
fn an_other_entry_is_found_by_every_recorded_format_label() {
    let other = captured(
        "Zeta, Alpha, Clipboard Viewer Ignore, CF_LOCALE",
        Kind::Other,
        Bundle::new(vec![
            plain(0xC000, "Zeta"),
            plain(0xC001, "Alpha"),
            plain(0xC002, "Clipboard Viewer Ignore"),
            plain(0xC003, "CF_LOCALE"),
        ]),
        None,
    );

    for label in ["Zeta", "Alpha", "Clipboard Viewer Ignore", "CF_LOCALE"] {
        let mut picker = Picker::new(&Settings::default());
        picker.capture(Capture::from_content(other.clone(), at(1)));
        picker.set_query(label);

        assert_eq!(
            picker.results().count(),
            1,
            "the Other entry is not found by {label:?}"
        );
    }
}

#[test]
fn byte_len_counts_display_text_retained_bytes_and_every_label() {
    let bundle = Bundle::new(vec![
        retained(49161, "PNG", &[9u8, 8, 7]),
        unretained(2, "CF_BITMAP"),
    ]);
    let entry = entry_of(captured("\u{f4e5} Image: PNG", Kind::Image, bundle, None));

    assert_eq!(entry.byte_len(), 29);
}

#[test]
fn held_size_of_a_restorable_entry_counts_retained_content_and_marker_bytes() {
    // "\u{f4e5} Image: PNG" is 14 bytes: the 3-byte glyph plus 1-byte space
    // prefix and the 10-byte "Image: PNG". "PNG" takes its 3-byte label plus 3
    // retained bytes, and "Marker" takes its 6-byte label plus its 4 retained
    // bytes. The Entry is restorable because PNG is Content with bytes, so Held
    // size matches eviction bytes: 14 + (3 + 3) + (6 + 4) = 30.
    let bundle = Bundle::new(vec![
        retained_as(49161, "PNG", &[9u8, 8, 7], FormatRole::Content),
        retained_as(0xC0DE, "Marker", &[0u8, 0, 0, 0], FormatRole::Marker),
    ]);
    let entry = entry_of(captured("\u{f4e5} Image: PNG", Kind::Image, bundle, None));

    assert!(entry.is_restorable());
    assert_eq!(entry.held_size(), 30);
    assert_eq!(entry.byte_len(), 30);
}

#[test]
fn held_size_of_a_view_only_entry_counts_text_and_labels_but_not_retained_bytes() {
    // "Marker, PNG" is 11 bytes. Every recorded label is charged: "Marker"
    // 6 and "PNG" 3. The Content format has no bytes, so the Entry stays
    // View-only and its retained 4-byte marker block is excluded: 11 + 6 + 3
    // = 20 held, while eviction charges 20 + 4 = 24.
    let bundle = Bundle::new(vec![
        retained_as(0xC0DE, "Marker", &[0u8, 0, 0, 0], FormatRole::Marker),
        unretained(49161, "PNG"),
    ]);
    let entry = entry_of(captured("Marker, PNG", Kind::Other, bundle, None));

    assert!(!entry.is_restorable());
    assert_eq!(entry.held_size(), 20);
    assert_eq!(entry.byte_len(), 24);
}

#[test]
fn byte_len_charges_a_files_prefix_and_line_break_to_the_display_text() {
    const DISPLAY: &str = "\u{f4a5} Files:\n/tmp/a.txt\n/tmp/b.txt";
    // The literal is 32 bytes: the 3-byte glyph plus 1-byte space prefix, then
    // "Files:" 6, the break 1, the first path 10, the break 1 and the second
    // path 10.
    assert_eq!(DISPLAY.len(), 32);
    let bundle = Bundle::new(vec![retained(15, "CF_HDROP", &[0u8; 24])]);
    let entry = entry_of(captured(DISPLAY, Kind::Files, bundle, Some(2)));

    // 32 bytes of Display text, then the CF_HDROP label (8) and its 24
    // retained bytes: 32 + 8 + 24 = 64.
    assert_eq!(entry.byte_len(), 64);
}

#[test]
fn a_dropped_representation_contributes_its_label_but_not_its_bytes() {
    let dropped = Representation::with_role(49161, "PNG", Some(4_096), None, FormatRole::Content);
    let entry = entry_of(captured(
        "\u{f4e5} Image: PNG",
        Kind::Image,
        Bundle::new(vec![dropped]),
        None,
    ));

    // 14 bytes of Display text plus the dropped format's 3-byte "PNG" label.
    assert_eq!(entry.byte_len(), 17);
}

#[test]
fn a_matching_fingerprint_collapses_the_head() {
    let bundle = Bundle::new(vec![retained(49161, "PNG", &[9u8, 8, 7])]);
    let mut picker = Picker::new(&Settings::default());
    picker.capture(Capture::from_content(
        captured("Image: 4×3, PNG", Kind::Image, bundle.clone(), None),
        at(1),
    ));
    picker.capture(Capture::from_content(
        captured("Image: 4×3, PNG (again)", Kind::Image, bundle, None),
        at(2),
    ));

    assert_eq!(picker.results().count(), 1);
    let entry = picker.results().next().expect("the captured entry").entry();
    assert_eq!(entry.display_text(), "Image: 4×3, PNG");
    assert_eq!(entry.recency(), at(1));
}

#[test]
fn the_same_display_text_with_a_different_bundle_does_not_collapse() {
    let mut picker = Picker::new(&Settings::default());
    picker.capture(Capture::from_content(
        captured(
            "Image: 4×3, PNG",
            Kind::Image,
            Bundle::new(vec![retained(49161, "PNG", &[9u8, 8, 7])]),
            None,
        ),
        at(1),
    ));
    picker.capture(Capture::from_content(
        captured(
            "Image: 4×3, PNG",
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
    assert_eq!(texts, ["Image: 4×3, PNG", "Image: 4×3, PNG"]);
}

#[test]
fn a_head_duplicate_whose_representations_arrive_reordered_collapses() {
    let bitmap = retained(2, "CF_BITMAP", &[0x42u8; 4]);
    let dib = retained(8, "CF_DIB", &[0x44u8; 8]);
    let mut picker = Picker::new(&Settings::default());
    picker.capture(Capture::from_content(
        captured(
            "Image: CF_DIB",
            Kind::Image,
            Bundle::new(vec![bitmap.clone(), dib.clone()]),
            None,
        ),
        at(1),
    ));
    picker.capture(Capture::from_content(
        captured(
            "Image: CF_DIB",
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
fn a_content_role_representation_with_bytes_is_restorable() {
    let content = captured(
        "Image: PNG",
        Kind::Image,
        Bundle::new(vec![retained_as(
            49161,
            "PNG",
            &[9u8, 8, 7],
            FormatRole::Content,
        )]),
        None,
    );

    assert!(content.is_restorable());
    assert!(entry_of(content).is_restorable());
}

#[test]
fn a_content_role_representation_with_bytes_is_restorable_even_when_process_local() {
    let content = captured(
        "Image: PNG",
        Kind::Image,
        Bundle::new(vec![
            retained_as(49161, "PNG", &[9u8, 8, 7], FormatRole::Content)
                .with_process_local_reference(),
        ]),
        None,
    );

    assert!(content.is_restorable());
    assert!(entry_of(content).is_restorable());
}

#[test]
fn each_non_content_role_alone_is_view_only() {
    for role in [FormatRole::Marker, FormatRole::Context, FormatRole::Denied] {
        let content = captured(
            "Non-content",
            Kind::Other,
            Bundle::new(vec![retained_as(0xC0DE, "Non-content", &[1u8, 2, 3], role)]),
            None,
        );

        assert!(!content.is_restorable(), "{role:?} alone is view-only");
        assert!(
            !entry_of(content).is_restorable(),
            "{role:?} alone is view-only"
        );
    }
}

#[test]
fn content_mixed_with_each_non_content_role_is_restorable() {
    for role in [FormatRole::Marker, FormatRole::Context, FormatRole::Denied] {
        let content = captured(
            "Image: PNG",
            Kind::Image,
            Bundle::new(vec![
                retained_as(49161, "PNG", &[9u8, 8, 7], FormatRole::Content),
                retained_as(0xC0DE, "Non-content", &[0u8, 0, 0, 0], role),
            ]),
            None,
        );

        assert!(content.is_restorable(), "Content + {role:?} is restorable");
        assert!(
            entry_of(content).is_restorable(),
            "Content + {role:?} is restorable"
        );
    }
}

#[test]
fn an_entry_whose_only_content_format_has_no_bytes_is_view_only() {
    let content = captured(
        "CF_BITMAP",
        Kind::Other,
        Bundle::new(vec![Representation::with_role(
            2,
            "CF_BITMAP",
            Some(64),
            None,
            FormatRole::Content,
        )]),
        None,
    );

    assert!(!content.is_restorable());
    assert!(!entry_of(content).is_restorable());
}

#[test]
fn a_retained_content_role_with_an_empty_byte_block_is_view_only() {
    let content = captured(
        "Empty",
        Kind::Other,
        Bundle::new(vec![retained_as(1, "Empty", &[], FormatRole::Content)]),
        None,
    );

    assert!(!content.is_restorable());
    assert!(!entry_of(content).is_restorable());
}

#[test]
fn a_kind_text_entry_with_an_empty_bundle_is_restorable() {
    let content = captured("alpha", Kind::Text, Bundle::default(), None);

    assert!(content.bundle().is_empty());
    assert!(content.is_restorable());
    assert!(entry_of(content).is_restorable());
}

#[test]
fn a_cf_locale_labelled_content_role_with_bytes_is_restorable() {
    let content = captured(
        "CF_LOCALE",
        Kind::Other,
        Bundle::new(vec![retained_as(
            0x0010,
            "CF_LOCALE",
            &[0u8, 0, 0, 0],
            FormatRole::Content,
        )]),
        None,
    );

    assert!(content.is_restorable());
    assert!(entry_of(content).is_restorable());
}

#[test]
fn a_context_role_alone_with_bytes_is_view_only() {
    let content = captured(
        "CF_LOCALE",
        Kind::Other,
        Bundle::new(vec![retained_as(
            0x0010,
            "CF_LOCALE",
            &[0u8, 0, 0, 0],
            FormatRole::Context,
        )]),
        None,
    );

    assert!(!content.is_restorable());
    assert!(!entry_of(content).is_restorable());
}

#[test]
fn a_marker_labelled_content_role_with_bytes_is_restorable() {
    let content = captured(
        "CanIncludeInClipboardHistory",
        Kind::Other,
        Bundle::new(vec![retained_as(
            0xC0DE,
            "CanIncludeInClipboardHistory",
            &[0u8, 0, 0, 0],
            FormatRole::Content,
        )]),
        None,
    );

    assert!(content.is_restorable());
    assert!(entry_of(content).is_restorable());
}

#[test]
fn entry_and_content_restorability_agree_for_the_same_content() {
    let cases = [
        (
            "restorable content role",
            captured(
                "Image: PNG",
                Kind::Image,
                Bundle::new(vec![retained_as(
                    49161,
                    "PNG",
                    &[9u8, 8, 7],
                    FormatRole::Content,
                )]),
                None,
            ),
        ),
        (
            "marker only",
            captured(
                "Marker",
                Kind::Other,
                Bundle::new(vec![retained_as(
                    0xC0DE,
                    "Marker",
                    &[0u8, 0, 0, 0],
                    FormatRole::Marker,
                )]),
                None,
            ),
        ),
        (
            "context only",
            captured(
                "CF_LOCALE",
                Kind::Other,
                Bundle::new(vec![retained_as(
                    0x0010,
                    "CF_LOCALE",
                    &[0u8, 0, 0, 0],
                    FormatRole::Context,
                )]),
                None,
            ),
        ),
        (
            "denied only",
            captured(
                "CF_BITMAP",
                Kind::Other,
                Bundle::new(vec![retained_as(
                    2,
                    "CF_BITMAP",
                    &[0u8, 0, 0, 0],
                    FormatRole::Denied,
                )]),
                None,
            ),
        ),
        (
            "content role without bytes",
            captured(
                "CF_BITMAP",
                Kind::Other,
                Bundle::new(vec![Representation::with_role(
                    2,
                    "CF_BITMAP",
                    Some(64),
                    None,
                    FormatRole::Content,
                )]),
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
        Bundle::new(vec![Representation::with_role(
            0x0110,
            "Custom Format",
            Some(3),
            Some(Arc::clone(&bytes)),
            FormatRole::Content,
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

#[test]
fn a_content_fingerprint_debug_hides_its_digest() {
    assert_eq!(
        format!("{:?}", ContentFingerprint::of_display_text("alpha")),
        "ContentFingerprint(..)"
    );
}

#[test]
fn entries_with_identical_content_and_recency_compare_equal_despite_different_ids() {
    let first = Entry::new("alpha", at(1));
    let second = Entry::new("alpha", at(1));

    assert_ne!(first.id(), second.id());
    assert_eq!(first, second);
}

#[test]
fn entries_with_different_content_compare_unequal() {
    let first = Entry::new("alpha", at(1));
    let second = Entry::new("beta", at(1));

    assert_ne!(first, second);
}

#[test]
fn entries_with_the_same_content_but_different_recency_compare_unequal() {
    let first = Entry::new("alpha", at(1));
    let second = Entry::new("alpha", at(2));

    assert_ne!(first, second);
}

#[test]
fn entries_with_identical_non_text_content_and_recency_compare_equal_despite_different_ids() {
    let content = captured(
        "Image: 4×3, PNG",
        Kind::Image,
        Bundle::new(vec![retained(49161, "PNG", &[9u8, 8, 7])]),
        None,
    );
    let first = entry_of(content.clone());
    let second = entry_of(content);

    assert_ne!(first.id(), second.id());
    assert_eq!(first, second);
}

#[test]
fn entries_with_different_non_text_content_compare_unequal() {
    let first = entry_of(captured(
        "Image: 4×3, PNG",
        Kind::Image,
        Bundle::new(vec![retained(49161, "PNG", &[9u8, 8, 7])]),
        None,
    ));
    let second = entry_of(captured(
        "Image: 4×3, PNG",
        Kind::Image,
        Bundle::new(vec![retained(49161, "PNG", &[9u8, 8, 6])]),
        None,
    ));

    assert_ne!(first, second);
}
