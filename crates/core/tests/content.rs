use std::sync::Arc;
use std::time::Duration;

use rappel_core::{
    Bundle, Capture, CapturedContent, Entry, Kind, Picker, RecencyTime, Representation, Settings,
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
fn captured_content_exposes_its_display_text_and_kind() {
    let content = CapturedContent::new("alpha\nbeta", Kind::Text, Bundle::default(), None);

    assert_eq!(content.display_text(), "alpha\nbeta");
    assert_eq!(content.kind(), Kind::Text);
    assert!(content.bundle().is_empty());
    assert_eq!(content.file_count(), None);
    assert_eq!(content.format_count(), 0);
}

#[test]
fn captured_content_counts_every_recorded_representation() {
    let content = CapturedContent::new(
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
    CapturedContent::new(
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
    let content = CapturedContent::new(
        "a.txt · b.txt",
        Kind::Files,
        Bundle::new(vec![plain(15, "CF_HDROP"), plain(1, "CF_TEXT")]),
        Some(2),
    );
    let mut picker = Picker::new(&Settings::default());
    picker.capture(Capture::from_content(content.clone(), at(1)));

    let entry = picker.results().next().expect("the captured entry").entry();
    assert_eq!(entry.display_text(), "a.txt · b.txt");
    assert_eq!(entry.kind(), Kind::Files);
    assert_eq!(entry.bundle(), content.bundle());
    assert_eq!(entry.file_count(), Some(2));
    assert_eq!(entry.format_count(), 2);
}

#[test]
fn an_entry_keeps_its_char_and_line_counts_from_the_display_text() {
    let content = CapturedContent::new("a\r\nb", Kind::Text, Bundle::default(), None);
    let mut picker = Picker::new(&Settings::default());
    picker.capture(Capture::from_content(content, at(1)));

    let entry = picker.results().next().expect("the captured entry").entry();
    assert_eq!(entry.char_count(), 3);
    assert_eq!(entry.line_count(), 2);
    assert_eq!(entry.byte_len(), 4);
}

#[test]
fn deduplication_compares_only_the_display_text_of_a_content_capture() {
    let mut picker = Picker::new(&Settings::default());
    picker.capture(Capture::from_content(image_content(), at(1)));
    picker.capture(Capture::from_content(
        CapturedContent::new(
            "Image · 4×3 · PNG",
            Kind::Image,
            Bundle::new(vec![plain(1, "CF_TEXT")]),
            None,
        ),
        at(2),
    ));

    assert_eq!(picker.results().count(), 1);
}

#[test]
fn a_marker_only_entry_is_view_only() {
    let content = CapturedContent::new(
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
    let content = CapturedContent::new(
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
    let content = CapturedContent::new(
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
    let content = CapturedContent::new(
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
    let content = CapturedContent::new(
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
    let content = CapturedContent::new("alpha", Kind::Text, Bundle::default(), None);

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
        let content = CapturedContent::new(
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
        let content = CapturedContent::new(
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
    let content = CapturedContent::new(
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
            CapturedContent::new(
                "PNG",
                Kind::Image,
                Bundle::new(vec![retained(49161, "PNG", &[9u8, 8, 7])]),
                None,
            ),
        ),
        (
            "marker only",
            CapturedContent::new(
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
            CapturedContent::new(
                "CF_LOCALE",
                Kind::Other,
                Bundle::new(vec![retained(0x0010, "CF_LOCALE", &[0u8, 0, 0, 0])]),
                None,
            ),
        ),
        (
            "no bytes only",
            CapturedContent::new(
                "CF_BITMAP",
                Kind::Other,
                Bundle::new(vec![unretained(2, "CF_BITMAP")]),
                None,
            ),
        ),
        (
            "Kind Text with an empty bundle",
            CapturedContent::new("alpha", Kind::Text, Bundle::default(), None),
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
    let content = CapturedContent::new(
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

    let promotion = picker.select(at(2)).expect("a highlighted entry");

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
