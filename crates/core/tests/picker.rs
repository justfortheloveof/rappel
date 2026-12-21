use std::hint::black_box;
use std::sync::Arc;
use std::time::{Duration, Instant};

use rappel_core::{
    Bundle, Capture, CapturedContent, ClearFilterField, ContentFingerprint, Entry, EntryId,
    FilterMode, FormatRole, Kind, MatchRange, Navigation, Picker, Promotion, RecencyTime,
    Representation, RestoreOutcome, Settings, SizeBudget,
};

/// The Display text of the marker-only fixture below.
const VIEW_ONLY_TEXT: &str = "CanIncludeInClipboardHistory";

/// The fingerprint a capture of `bundle` carries, folded from its components in
/// any order.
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

/// The fingerprint folding one ordinary read block.
fn read_block_fingerprint(format_id: u32, bytes: &[u8]) -> ContentFingerprint {
    let mut builder = ContentFingerprint::builder();
    builder.block(format_id, bytes);
    builder.finish()
}

/// Kind Text content carrying an explicit read-block fingerprint.
fn text_content(text: &str, bytes: &[u8]) -> CapturedContent {
    CapturedContent::new(
        text,
        Kind::Text,
        Bundle::default(),
        None,
        read_block_fingerprint(13, bytes),
    )
}

/// Non-text content retaining one custom block holding `bytes`.
fn other_content(display_text: &str, bytes: &[u8]) -> CapturedContent {
    let bundle = Bundle::new(vec![Representation::with_role(
        0x0110,
        "Custom Format",
        Some(bytes.len() as u64),
        Some(Arc::from(bytes)),
        FormatRole::Content,
    )]);
    let fingerprint = read_block_fingerprint(0x0110, bytes);
    CapturedContent::new(display_text, Kind::Other, bundle, None, fingerprint)
}

/// A capture whose only Representation has the Marker role, so it can be
/// inspected but never selected.
fn view_only_content() -> CapturedContent {
    let bundle = Bundle::new(vec![Representation::with_role(
        0xC0DE,
        VIEW_ONLY_TEXT,
        Some(4),
        Some(Arc::from(&[0u8, 0, 0, 0][..])),
        FormatRole::Marker,
    )]);
    let fingerprint = fingerprint_of(&bundle);
    CapturedContent::new(VIEW_ONLY_TEXT, Kind::Other, bundle, None, fingerprint)
}

fn at(seconds: u64) -> RecencyTime {
    RecencyTime::new(Duration::from_secs(seconds))
}

const DAY: Duration = Duration::from_secs(24 * 60 * 60);

fn settings_with_limits(max_entries: u32, size_budget: u64, age_window_days: u32) -> Settings {
    Settings {
        max_entries,
        size_budget: SizeBudget::new(size_budget),
        age_window_days,
        ..Settings::default()
    }
}

fn settings_with_mode(filter_mode: FilterMode) -> Settings {
    Settings {
        filter_mode,
        ..Settings::default()
    }
}

fn settings_clearing(clear_filter_field: ClearFilterField) -> Settings {
    Settings {
        clear_filter_field,
        ..Settings::default()
    }
}

/// "one", "two" and "three" captured oldest first, filtered by "o" in
/// Substring mode, so "two" and "one" are the results with "one" highlighted.
fn picker_filtered_by_o(clear_filter_field: ClearFilterField) -> Picker {
    let settings = Settings {
        filter_mode: FilterMode::Substring,
        ..settings_clearing(clear_filter_field)
    };
    let mut picker = Picker::new(&settings);
    for (index, text) in ["one", "two", "three"].into_iter().enumerate() {
        picker.capture(Capture::new(text, at(index as u64 + 1)));
    }
    picker.set_query("o");
    picker.highlight_rank(1);
    picker
}

/// Captures `texts` oldest first, then opens the window as a summon would.
fn picker_with(texts: &[&str]) -> Picker {
    let mut picker = Picker::new(&Settings::default());
    for (index, text) in texts.iter().enumerate() {
        picker.capture(Capture::new(*text, at(index as u64 + 1)));
    }
    picker.open_window(at(texts.len() as u64 + 1));
    picker
}

/// The History, newest first, as read through an empty query.
fn entries(picker: &Picker) -> Vec<&Entry> {
    picker.results().map(|result| result.entry()).collect()
}

fn texts(picker: &Picker) -> Vec<&str> {
    entries(picker)
        .into_iter()
        .map(Entry::display_text)
        .collect()
}

fn recencies(picker: &Picker) -> Vec<RecencyTime> {
    entries(picker).into_iter().map(Entry::recency).collect()
}

fn result_texts(picker: &Picker) -> Vec<&str> {
    picker
        .results()
        .map(|result| result.display_text())
        .collect()
}

fn result_ranges(picker: &Picker) -> Vec<Vec<MatchRange>> {
    picker
        .results()
        .map(|result| result.ranges().to_vec())
        .collect()
}

fn result_snapshot(picker: &Picker) -> Vec<(EntryId, String, Vec<MatchRange>)> {
    picker
        .results()
        .map(|result| {
            (
                result.id(),
                result.display_text().to_owned(),
                result.ranges().to_vec(),
            )
        })
        .collect()
}

fn highlighted_text(picker: &Picker) -> Option<&str> {
    picker.highlighted().map(|result| result.display_text())
}

fn char_counts(picker: &Picker) -> Vec<usize> {
    picker
        .results()
        .map(|result| result.entry().char_count())
        .collect()
}

fn line_counts(picker: &Picker) -> Vec<usize> {
    picker
        .results()
        .map(|result| result.entry().line_count())
        .collect()
}

#[test]
fn capture_builds_a_history_ordered_newest_first() {
    let mut picker = Picker::new(&Settings::default());
    picker.capture(Capture::new("alpha", at(1)));
    picker.capture(Capture::new("beta", at(2)));
    picker.capture(Capture::new("alpha", at(3)));

    let entries = entries(&picker);
    assert_eq!(entries.len(), 3);
    assert_eq!(entries[0].display_text(), "alpha");
    assert_eq!(entries[0].recency(), at(3));
    assert_eq!(entries[1].display_text(), "beta");
    assert_eq!(entries[1].recency(), at(2));
    assert_eq!(entries[2].display_text(), "alpha");
    assert_eq!(entries[2].recency(), at(1));
}

#[test]
fn capture_ignores_a_zero_byte_text() {
    let mut picker = Picker::new(&Settings::default());
    picker.capture(Capture::new("", at(1)));
    assert!(entries(&picker).is_empty());
}

#[test]
fn capture_stores_whitespace_only_text() {
    let mut picker = Picker::new(&Settings::default());
    picker.capture(Capture::new(" \t\n", at(2)));
    let entries = entries(&picker);
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].display_text(), " \t\n");
    assert_eq!(entries[0].recency(), at(2));
}

#[test]
fn entry_byte_len_counts_utf8_bytes_of_display_text() {
    let mut picker = Picker::new(&Settings::default());
    picker.capture(Capture::new("é😀", at(1)));
    assert_eq!(entries(&picker)[0].byte_len(), 6);
}

#[test]
fn kind_text_line_ending_equivalence_overrides_a_different_fingerprint() {
    for (head, candidate) in [("a\r\nb", "a\nb"), ("a\nb", "a\r\nb")] {
        let mut picker = Picker::new(&Settings::default());
        picker.capture(Capture::from_content(
            text_content(head, b"head block"),
            at(1),
        ));
        picker.capture(Capture::from_content(
            text_content(candidate, b"candidate block"),
            at(5),
        ));

        assert_eq!(texts(&picker), [head], "{head:?} then {candidate:?}");
        assert_eq!(recencies(&picker), [at(1)]);
    }
}

#[test]
fn a_lone_carriage_return_before_a_line_break_is_not_folded_away() {
    let mut picker = Picker::new(&Settings::default());
    picker.capture(Capture::new("a\r\r\nb", at(1)));
    picker.capture(Capture::new("a\r\nb", at(2)));

    assert_eq!(texts(&picker), ["a\r\nb", "a\r\r\nb"]);
}

#[test]
fn a_non_text_pair_is_not_line_ending_folded() {
    let mut picker = Picker::new(&Settings::default());
    picker.capture(Capture::from_content(
        other_content("a\r\nb", &[1u8, 2, 3]),
        at(1),
    ));
    picker.capture(Capture::from_content(
        other_content("a\nb", &[4u8, 5, 6]),
        at(2),
    ));

    assert_eq!(texts(&picker), ["a\nb", "a\r\nb"]);
}

#[test]
fn an_oversized_non_text_entry_is_kept_as_the_only_entry_and_a_later_capture_evicts_it() {
    let mut picker = Picker::new(&settings_with_limits(10, 10, 1));
    picker.capture(Capture::from_content(
        other_content("Image, 4×3, PNG", &[9u8; 32]),
        at(1),
    ));
    assert_eq!(entries(&picker).len(), 1);

    picker.capture(Capture::new("x", at(2)));

    assert_eq!(texts(&picker), ["x"]);
}

#[test]
fn char_count_counts_codepoints_of_the_rendered_text() {
    for text in ["abc", "a\u{0301}😀", "a\r\nb", "a\rb"] {
        assert_eq!(char_counts(&picker_with(&[text])), [3], "{text:?}");
    }
}

#[test]
fn line_ending_equivalent_entries_show_the_same_count() {
    let picker = picker_with(&["a\nb", "x", "a\r\nb"]);

    assert_eq!(texts(&picker), ["a\r\nb", "x", "a\nb"]);
    assert_eq!(char_counts(&picker), [3, 1, 3]);
}

#[test]
fn line_count_of_one_line_entry_is_one() {
    assert_eq!(line_counts(&picker_with(&["ab"])), [1]);
}

#[test]
fn line_count_counts_a_trailing_break_as_an_empty_line() {
    assert_eq!(line_counts(&picker_with(&["ab\n"])), [2]);
}

#[test]
fn line_count_counts_adjacent_breaks() {
    assert_eq!(line_counts(&picker_with(&["a\n\nb"])), [3]);
}

#[test]
fn line_count_of_a_lone_newline_is_two() {
    assert_eq!(line_counts(&picker_with(&["\n"])), [2]);
}

#[test]
fn a_lone_carriage_return_is_not_a_line_break() {
    assert_eq!(line_counts(&picker_with(&["a\rb"])), [1]);
}

#[test]
fn a_crlf_break_counts_as_one_line_break() {
    assert_eq!(line_counts(&picker_with(&["a\r\nb"])), [2]);
}

#[test]
fn line_count_matches_for_line_ending_equivalent_non_head_entries() {
    let picker = picker_with(&["a\nb", "x", "a\r\nb", "y"]);

    assert_eq!(texts(&picker), ["y", "a\r\nb", "x", "a\nb"]);
    assert_eq!(line_counts(&picker), [1, 2, 1, 2]);
}

#[test]
fn capture_ignores_a_consecutive_duplicate_without_refreshing_recency() {
    let mut picker = Picker::new(&Settings::default());
    picker.capture(Capture::new("alpha", at(1)));
    picker.capture(Capture::new("alpha", at(5)));

    let entries = entries(&picker);
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].display_text(), "alpha");
    assert_eq!(entries[0].recency(), at(1));
}

#[test]
fn capture_drops_a_line_ending_equivalent_capture_keeping_the_crlf_head() {
    let mut picker = Picker::new(&Settings::default());
    picker.capture(Capture::new("a\r\nb", at(1)));
    picker.capture(Capture::new("a\nb", at(5)));

    assert_eq!(texts(&picker), ["a\r\nb"]);
    assert_eq!(recencies(&picker), [at(1)]);
    assert_eq!(entries(&picker)[0].byte_len(), 4);
}

#[test]
fn capture_drops_a_line_ending_equivalent_capture_keeping_the_lf_head() {
    let mut picker = Picker::new(&Settings::default());
    picker.capture(Capture::new("a\nb", at(1)));
    picker.capture(Capture::new("a\r\nb", at(5)));

    assert_eq!(texts(&picker), ["a\nb"]);
    assert_eq!(recencies(&picker), [at(1)]);
    assert_eq!(entries(&picker)[0].byte_len(), 3);
}

#[test]
fn capture_still_drops_a_byte_identical_multiline_candidate() {
    let mut picker = Picker::new(&Settings::default());
    picker.capture(Capture::new("a\r\nb", at(1)));
    picker.capture(Capture::new("a\r\nb", at(5)));

    assert_eq!(texts(&picker), ["a\r\nb"]);
    assert_eq!(recencies(&picker), [at(1)]);
}

#[test]
fn capture_accepts_a_line_ending_equivalent_text_on_a_non_head_entry() {
    let mut picker = Picker::new(&Settings::default());
    picker.capture(Capture::new("a\r\nb", at(1)));
    picker.capture(Capture::new("between", at(2)));
    picker.capture(Capture::new("a\nb", at(3)));

    assert_eq!(texts(&picker), ["a\nb", "between", "a\r\nb"]);
    assert_eq!(recencies(&picker), [at(3), at(2), at(1)]);
    assert_eq!(entries(&picker)[2].byte_len(), 4);
}

#[test]
fn a_dropped_line_ending_equivalent_capture_does_not_enforce_limits() {
    let mut picker = Picker::new(&settings_with_limits(10, 1_000, 1));
    picker.capture(Capture::new("a\r\nb", at(1)));
    // This time would expire the head if the dropped candidate reached enforce.
    picker.capture(Capture::new("a\nb", at(1 + DAY.as_secs())));

    assert_eq!(texts(&picker), ["a\r\nb"]);
    assert_eq!(recencies(&picker), [at(1)]);
}

#[test]
fn capture_compares_text_byte_for_byte_without_case_folding_normalising_or_trimming() {
    let mut picker = Picker::new(&Settings::default());
    picker.capture(Capture::new("alpha", at(1)));
    picker.capture(Capture::new("alpha ", at(2)));
    picker.capture(Capture::new("Alpha", at(3)));
    picker.capture(Capture::new("e\u{301}", at(4)));
    picker.capture(Capture::new("\u{e9}", at(5)));

    let texts = texts(&picker);
    assert_eq!(texts, ["\u{e9}", "e\u{301}", "Alpha", "alpha ", "alpha"]);
}

#[test]
fn requesting_a_selection_preserves_identity_and_content_without_changing_state() {
    let mut picker = Picker::new(&settings_with_mode(FilterMode::Substring));
    picker.capture(Capture::new("one", at(1)));
    picker.capture(Capture::new("two", at(2)));
    picker.set_query("o");
    picker.highlight_rank(1);
    assert_eq!(highlighted_text(&picker), Some("one"));

    let before_results = result_snapshot(&picker);
    let before_recencies = recencies(&picker);
    let before_highlight = picker.highlight();
    let (chosen_id, chosen_text) = {
        let chosen = picker.highlighted().expect("a highlighted entry");
        (chosen.id(), chosen.display_text().to_owned())
    };

    let request = picker
        .request_selection()
        .expect("a restorable highlighted entry");

    assert_eq!(request.id(), chosen_id);
    assert_eq!(request.content().display_text(), chosen_text);
    assert_eq!(result_snapshot(&picker), before_results);
    assert_eq!(recencies(&picker), before_recencies);
    assert_eq!(picker.highlight(), before_highlight);
    assert_eq!(result_texts(&picker), ["two", "one"]);
}

#[test]
fn requesting_a_selection_preserves_the_full_captured_content() {
    let content = other_content("Report", &[7u8, 8, 9]);
    let mut picker = Picker::new(&Settings::default());
    picker.capture(Capture::from_content(content.clone(), at(1)));

    let request = picker
        .request_selection()
        .expect("a restorable highlighted entry");

    assert_eq!(request.content(), &content);
    let original_bytes = content
        .bundle()
        .get(0)
        .expect("the retained format")
        .bytes()
        .expect("retained bytes");
    let requested_bytes = request
        .content()
        .bundle()
        .get(0)
        .expect("the retained format")
        .bytes()
        .expect("retained bytes");
    assert!(Arc::ptr_eq(original_bytes, requested_bytes));
    assert_eq!(request.content(), &content);
}

#[test]
fn a_rejected_selection_completion_leaves_history_query_highlight_and_results_untouched() {
    let mut picker = Picker::new(&settings_with_mode(FilterMode::Substring));
    picker.capture(Capture::new("one", at(1)));
    picker.capture(Capture::new("two", at(2)));
    picker.capture(Capture::new("three", at(3)));
    picker.set_query("o");
    picker.highlight_rank(1);
    let request = picker
        .request_selection()
        .expect("a restorable highlighted entry");
    let before_results = result_snapshot(&picker);
    let before_recencies = recencies(&picker);
    let before_highlight = picker.highlight();

    let completed = picker.complete_selection(&request, RestoreOutcome::Rejected, at(9));

    assert!(completed.is_none());
    assert_eq!(result_snapshot(&picker), before_results);
    assert_eq!(recencies(&picker), before_recencies);
    assert_eq!(picker.highlight(), before_highlight);
    assert_eq!(result_texts(&picker), ["two", "one"]);
    assert_eq!(highlighted_text(&picker), Some("one"));
}

#[test]
fn accepted_completion_promotes_the_requested_entry_even_after_the_highlight_moved() {
    let mut picker = Picker::new(&Settings::default());
    picker.capture(Capture::new("alpha", at(1)));
    picker.capture(Capture::new("beta", at(2)));
    picker.capture(Capture::new("gamma", at(3)));
    picker.highlight_rank(2);
    let request = picker
        .request_selection()
        .expect("a restorable highlighted entry");
    let requested_id = request.id();
    picker.highlight_rank(0);
    assert_eq!(highlighted_text(&picker), Some("gamma"));

    let promoted = picker
        .complete_selection(&request, RestoreOutcome::Accepted, at(9))
        .expect("the requested entry is still in History");

    assert_eq!(promoted.content().display_text(), "alpha");
    assert_eq!(promoted.recency(), at(9));
    assert_eq!(texts(&picker), ["alpha", "gamma", "beta"]);
    assert_eq!(result_texts(&picker), ["alpha", "gamma", "beta"]);
    assert_eq!(picker.highlight(), Some(0));
    assert_eq!(
        picker.highlighted().expect("the promoted result").id(),
        requested_id
    );
}

#[test]
fn accepted_completion_of_an_evicted_entry_reinserts_it_with_acceptance_recency_and_clears_the_query()
 {
    let settings = Settings {
        filter_mode: FilterMode::Substring,
        ..settings_with_limits(1, 1_000, 1)
    };
    let mut picker = Picker::new(&settings);
    picker.capture(Capture::new("alpha", at(1)));
    picker.set_query("alpha");
    let request = picker
        .request_selection()
        .expect("a restorable highlighted entry");
    let requested_id = request.id();
    picker.capture(Capture::new("beta", at(2)));
    assert!(picker.highlighted().is_none());

    let promoted = picker
        .complete_selection(&request, RestoreOutcome::Accepted, at(9))
        .expect("an accepted completion promotes the evicted entry");

    assert_eq!(promoted.content().display_text(), "alpha");
    assert_eq!(promoted.recency(), at(9));
    assert_eq!(texts(&picker), ["alpha"]);
    assert_eq!(result_texts(&picker), ["alpha"]);
    assert!(picker.results().all(|result| result.ranges().is_empty()));
    assert_eq!(picker.highlight(), Some(0));
    assert_eq!(highlighted_text(&picker), Some("alpha"));
    assert_eq!(
        picker.highlighted().expect("the promoted result").id(),
        requested_id
    );
    assert_eq!(request.content().display_text(), "alpha");
}

#[test]
fn reinsertion_of_an_evicted_entry_enforces_the_count_limit() {
    let mut picker = Picker::new(&settings_with_limits(2, 1_000, 1));
    picker.capture(Capture::new("alpha", at(1)));
    let request = picker
        .request_selection()
        .expect("a restorable highlighted entry");
    picker.capture(Capture::new("beta", at(2)));
    picker.capture(Capture::new("gamma", at(3)));
    assert_eq!(texts(&picker), ["gamma", "beta"]);

    let promoted = picker
        .complete_selection(&request, RestoreOutcome::Accepted, at(9))
        .expect("an accepted completion promotes the evicted entry");

    assert_eq!(promoted.content().display_text(), "alpha");
    assert_eq!(texts(&picker), ["alpha", "gamma"]);
    assert_eq!(recencies(&picker), [at(9), at(3)]);
}

#[test]
fn reinsertion_of_an_evicted_entry_enforces_the_byte_limit() {
    let mut picker = Picker::new(&settings_with_limits(10, 4, 1));
    picker.capture(Capture::new("aaa", at(1)));
    let request = picker
        .request_selection()
        .expect("a restorable highlighted entry");
    picker.capture(Capture::new("bbbb", at(2)));
    assert_eq!(texts(&picker), ["bbbb"]);

    let promoted = picker
        .complete_selection(&request, RestoreOutcome::Accepted, at(9))
        .expect("an accepted completion promotes the evicted entry");

    assert_eq!(promoted.content().display_text(), "aaa");
    assert_eq!(texts(&picker), ["aaa"]);
    assert_eq!(recencies(&picker), [at(9)]);
}

#[test]
fn reinsertion_of_an_evicted_entry_preserves_its_full_captured_content() {
    let content = other_content("Report", &[7u8, 8, 9]);
    let mut picker = Picker::new(&settings_with_limits(1, 1_000, 1));
    picker.capture(Capture::from_content(content.clone(), at(1)));
    let request = picker
        .request_selection()
        .expect("a restorable highlighted entry");
    picker.capture(Capture::new("evictor", at(2)));
    assert_eq!(texts(&picker), ["evictor"]);

    let promoted = picker
        .complete_selection(&request, RestoreOutcome::Accepted, at(9))
        .expect("an accepted completion promotes the evicted entry");

    assert_eq!(promoted.content(), &content);
    assert_eq!(promoted.content().kind(), Kind::Other);
    assert_eq!(promoted.content().bundle(), content.bundle());
    assert_eq!(promoted.content().fingerprint(), content.fingerprint());
    assert!(promoted.content().is_restorable());
    let entry = entries(&picker)[0];
    assert_eq!(entry.display_text(), "Report");
    assert_eq!(entry.kind(), Kind::Other);
    assert_eq!(entry.bundle(), content.bundle());
    assert_eq!(entry.fingerprint(), content.fingerprint());
    assert!(entry.is_restorable());
}

#[test]
fn reinsertion_enforces_limits_changed_while_a_restore_is_pending() {
    let mut picker = Picker::new(&settings_with_limits(2, 1_000, 1));
    picker.capture(Capture::new("alpha", at(1)));
    let request = picker
        .request_selection()
        .expect("a restorable highlighted entry");
    picker.capture(Capture::new("beta", at(2)));
    picker.capture(Capture::new("gamma", at(3)));
    assert_eq!(texts(&picker), ["gamma", "beta"]);

    picker.apply_settings(&settings_with_limits(1, 1_000, 1), at(4));
    assert_eq!(texts(&picker), ["gamma"]);

    let promoted = picker
        .complete_selection(&request, RestoreOutcome::Accepted, at(9))
        .expect("an accepted completion promotes the evicted entry");

    assert_eq!(promoted.content().display_text(), "alpha");
    assert_eq!(promoted.recency(), at(9));
    assert_eq!(texts(&picker), ["alpha"]);
    assert_eq!(recencies(&picker), [at(9)]);
}

#[test]
fn reinsertion_of_an_evicted_entry_enforces_the_age_limit_at_acceptance() {
    let mut picker = Picker::new(&settings_with_limits(10, 1_000, 1));
    picker.capture(Capture::new("alpha", at(0)));
    let request = picker
        .request_selection()
        .expect("a restorable highlighted entry");
    picker.capture(Capture::new("beta", at(DAY.as_secs())));
    assert_eq!(texts(&picker), ["beta"]);
    let acceptance = at(3 * DAY.as_secs());

    let promoted = picker
        .complete_selection(&request, RestoreOutcome::Accepted, acceptance)
        .expect("an accepted completion promotes the evicted entry");

    assert_eq!(promoted.content().display_text(), "alpha");
    assert_eq!(promoted.recency(), acceptance);
    assert_eq!(texts(&picker), ["alpha"]);
    assert_eq!(recencies(&picker), [acceptance]);
}

#[test]
fn promotion_of_a_present_entry_does_not_create_a_duplicate() {
    let mut picker = Picker::new(&Settings::default());
    picker.capture(Capture::new("alpha", at(1)));
    picker.capture(Capture::new("beta", at(2)));
    picker.capture(Capture::new("alpha", at(3)));
    picker.highlight_rank(2);
    let request = picker
        .request_selection()
        .expect("a restorable highlighted entry");
    let requested_id = request.id();

    let promoted = picker
        .complete_selection(&request, RestoreOutcome::Accepted, at(9))
        .expect("the requested entry is still in History");

    assert_eq!(promoted.content().display_text(), "alpha");
    assert_eq!(texts(&picker), ["alpha", "alpha", "beta"]);
    assert_eq!(entries(&picker).len(), 3);
    assert_eq!(
        picker.highlighted().expect("the promoted result").id(),
        requested_id
    );
}

#[test]
fn a_rejected_completion_of_an_evicted_entry_does_not_resurrect_it() {
    let settings = Settings {
        filter_mode: FilterMode::Substring,
        ..settings_with_limits(2, 1_000, 1)
    };
    let mut picker = Picker::new(&settings);
    picker.capture(Capture::new("alpha", at(1)));
    picker.capture(Capture::new("gamma", at(2)));
    picker.set_query("a");
    picker.highlight_rank(1);
    assert_eq!(highlighted_text(&picker), Some("alpha"));
    let request = picker
        .request_selection()
        .expect("a restorable highlighted entry");
    picker.capture(Capture::new("beta", at(3)));
    let before_results = result_snapshot(&picker);
    let before_recencies = recencies(&picker);
    let before_highlight = picker.highlight();
    assert_eq!(result_texts(&picker), ["beta", "gamma"]);
    assert_eq!(highlighted_text(&picker), Some("beta"));

    let completed = picker.complete_selection(&request, RestoreOutcome::Rejected, at(9));

    assert!(completed.is_none());
    assert_eq!(result_snapshot(&picker), before_results);
    assert_eq!(recencies(&picker), before_recencies);
    assert_eq!(picker.highlight(), before_highlight);
    assert_eq!(result_texts(&picker), ["beta", "gamma"]);
    assert_eq!(highlighted_text(&picker), Some("beta"));
    assert_eq!(picker.result_count(), 2);
}

#[test]
fn a_capture_while_a_selection_is_pending_updates_history_and_follows_the_highlight() {
    let mut picker = Picker::new(&Settings::default());
    picker.capture(Capture::new("alpha", at(1)));
    picker.capture(Capture::new("beta", at(2)));
    picker.highlight_rank(1);
    assert_eq!(highlighted_text(&picker), Some("alpha"));
    let request = picker
        .request_selection()
        .expect("a restorable highlighted entry");
    let requested_id = request.id();

    picker.capture(Capture::new("gamma", at(3)));

    assert_eq!(result_texts(&picker), ["gamma", "beta", "alpha"]);
    assert_eq!(picker.highlight(), Some(2));
    assert_eq!(highlighted_text(&picker), Some("alpha"));
    assert_eq!(
        picker.highlighted().expect("the followed result").id(),
        requested_id
    );

    let promoted = picker
        .complete_selection(&request, RestoreOutcome::Accepted, at(9))
        .expect("the requested entry is still in History");
    assert_eq!(promoted.content().display_text(), "alpha");
    assert_eq!(result_texts(&picker), ["alpha", "gamma", "beta"]);
    assert_eq!(
        picker.highlighted().expect("the promoted result").id(),
        requested_id
    );
}

#[test]
fn selection_promotes_entry_and_refreshes_recency() {
    let mut picker = Picker::new(&Settings::default());
    picker.capture(Capture::new("alpha", at(1)));
    picker.capture(Capture::new("beta", at(2)));
    picker.capture(Capture::new("gamma", at(3)));

    picker.highlight_rank(2);
    let request = picker.request_selection().expect("a highlighted entry");
    let promoted: Promotion = picker
        .complete_selection(&request, RestoreOutcome::Accepted, at(9))
        .expect("a highlighted entry");

    let texts = texts(&picker);
    assert_eq!(texts, ["alpha", "gamma", "beta"]);
    assert_eq!(promoted.content().display_text(), "alpha");
    assert_eq!(promoted.recency(), at(9));
    assert_eq!(entries(&picker)[0].recency(), at(9));
}

#[test]
fn selection_of_the_newest_entry_refreshes_its_recency() {
    let mut picker = Picker::new(&Settings::default());
    picker.capture(Capture::new("alpha", at(1)));
    picker.capture(Capture::new("beta", at(2)));

    picker.highlight_rank(0);
    let request = picker.request_selection().expect("a highlighted entry");
    picker
        .complete_selection(&request, RestoreOutcome::Accepted, at(9))
        .expect("a highlighted entry");

    let texts = texts(&picker);
    assert_eq!(texts, ["beta", "alpha"]);
    assert_eq!(entries(&picker).len(), 2);
    assert_eq!(entries(&picker)[0].recency(), at(9));
}

#[test]
fn selection_preserves_adjacent_identical_entries() {
    let mut picker = Picker::new(&Settings::default());
    picker.capture(Capture::new("alpha", at(1)));
    picker.capture(Capture::new("beta", at(2)));
    picker.capture(Capture::new("alpha", at(3)));

    picker.highlight_rank(2);
    let request = picker.request_selection().expect("a highlighted entry");
    picker
        .complete_selection(&request, RestoreOutcome::Accepted, at(9))
        .expect("a highlighted entry");

    let texts = texts(&picker);
    assert_eq!(texts, ["alpha", "alpha", "beta"]);
    let recencies = recencies(&picker);
    assert_eq!(recencies, [at(9), at(3), at(2)]);
}

#[test]
fn history_limits_derive_from_settings_with_age_window_in_days() {
    let two_days = Settings {
        age_window_days: 2,
        ..Settings::default()
    };

    let mut younger = Picker::new(&Settings::default());
    younger.capture(Capture::new("boundary", at(100)));
    younger.apply_settings(&two_days, at(100 + 2 * DAY.as_secs() - 1));
    assert_eq!(texts(&younger), ["boundary"]);

    let mut expired = Picker::new(&Settings::default());
    expired.capture(Capture::new("boundary", at(100)));
    expired.apply_settings(&two_days, at(100 + 2 * DAY.as_secs()));
    assert!(texts(&expired).is_empty());
}

#[test]
fn capture_evicts_oldest_entries_down_to_configured_count() {
    let mut picker = Picker::new(&settings_with_limits(2, 1_000, 1));
    picker.capture(Capture::new("alpha", at(1)));
    picker.capture(Capture::new("beta", at(2)));
    picker.capture(Capture::new("gamma", at(3)));

    assert_eq!(texts(&picker), ["gamma", "beta"]);
}

#[test]
fn budget_counts_ascii_text_bytes_and_ignores_metadata() {
    let mut picker = Picker::new(&settings_with_limits(10, 9, 1));
    picker.capture(Capture::new("aaa", at(1)));
    picker.capture(Capture::new("bbb", at(2)));
    picker.capture(Capture::new("ccc", at(3)));
    assert_eq!(texts(&picker), ["ccc", "bbb", "aaa"]);

    picker.capture(Capture::new("dddd", at(4)));
    assert_eq!(texts(&picker), ["dddd", "ccc"]);
}

#[test]
fn budget_counts_one_thousand_ascii_characters_as_one_thousand_bytes() {
    let mut picker = Picker::new(&settings_with_limits(10, 1_000, 1));
    picker.capture(Capture::new("a".repeat(1_000), at(1)));
    assert_eq!(entries(&picker).len(), 1);

    picker.capture(Capture::new("b", at(2)));
    assert_eq!(texts(&picker), ["b"]);
}

#[test]
fn budget_counts_an_emoji_as_four_bytes_not_two_utf16_units() {
    let mut picker = Picker::new(&settings_with_limits(10, 3, 1));
    picker.capture(Capture::new("😀", at(1)));
    assert_eq!(entries(&picker).len(), 1);
    assert_eq!(entries(&picker)[0].display_text(), "😀");

    picker.capture(Capture::new("x", at(2)));
    assert_eq!(texts(&picker), ["x"]);
}

#[test]
fn eviction_charges_a_view_only_entries_retained_marker_block() {
    // The View-only marker Entry holds 56 bytes by the Held-size rule but is
    // charged 60 bytes by eviction because it retains a 4-byte marker block.
    // A budget of 60 fits its Held size plus a 1-byte text Entry (56 + 1 = 57)
    // but not its eviction charge plus that Entry (60 + 1 = 61), so eviction
    // must still drop it.
    let mut picker = Picker::new(&settings_with_limits(10, 60, 1));
    picker.capture(Capture::from_content(view_only_content(), at(1)));
    let marker_entry = entries(&picker)[0];
    assert_eq!(marker_entry.held_size(), 56);
    assert_eq!(marker_entry.byte_len(), 60);

    picker.capture(Capture::new("x", at(2)));

    assert_eq!(texts(&picker), ["x"]);
}

#[test]
fn oversized_capture_is_kept_whole_as_the_only_entry() {
    let mut picker = Picker::new(&settings_with_limits(10, 10, 1));
    picker.capture(Capture::new("small", at(1)));
    picker.capture(Capture::new("x".repeat(40), at(2)));
    assert_eq!(entries(&picker).len(), 1);
    assert_eq!(entries(&picker)[0].display_text(), "x".repeat(40));

    picker.capture(Capture::new("y".repeat(40), at(3)));
    assert_eq!(entries(&picker).len(), 1);
    assert_eq!(entries(&picker)[0].display_text(), "y".repeat(40));
}

#[test]
fn entry_expires_when_age_reaches_window_and_younger_survives() {
    let mut picker = Picker::new(&settings_with_limits(10, 1_000, 1));
    picker.capture(Capture::new("boundary", at(100)));

    picker.open_window(at(100 + DAY.as_secs() - 1));
    assert_eq!(texts(&picker), ["boundary"]);

    picker.open_window(at(100 + DAY.as_secs()));
    assert!(entries(&picker).is_empty());
}

#[test]
fn expired_only_entry_leaves_empty_history_on_window_open() {
    let mut picker = Picker::new(&settings_with_limits(10, 1_000, 1));
    picker.capture(Capture::new("solo", at(0)));

    picker.open_window(at(DAY.as_secs()));
    assert!(entries(&picker).is_empty());

    picker.capture(Capture::new("fresh", at(DAY.as_secs())));
    assert_eq!(texts(&picker), ["fresh"]);
}

#[test]
fn expired_entries_are_dropped_on_next_capture_after_idling() {
    let mut picker = Picker::new(&settings_with_limits(10, 1_000, 1));
    picker.capture(Capture::new("stale", at(0)));
    picker.capture(Capture::new("fresh", at(DAY.as_secs())));

    assert_eq!(texts(&picker), ["fresh"]);
}

#[test]
fn changed_limits_apply_when_settings_are_applied_and_on_window_open() {
    let mut picker = Picker::new(&settings_with_limits(10, 1_000, 1));
    picker.capture(Capture::new("alpha", at(1)));
    picker.capture(Capture::new("beta", at(2)));

    picker.apply_settings(&settings_with_limits(1, 1_000, 1), at(3));
    assert_eq!(texts(&picker), ["beta"]);

    picker.apply_settings(&settings_with_limits(3, 1_000, 1), at(4));
    picker.capture(Capture::new("gamma", at(4)));
    assert_eq!(texts(&picker), ["gamma", "beta"]);

    picker.open_window(at(2 + DAY.as_secs()));
    assert_eq!(texts(&picker), ["gamma"]);
}

#[test]
fn eviction_removes_oldest_when_all_limits_are_exceeded() {
    let mut picker = Picker::new(&settings_with_limits(1, 3, 1));
    picker.capture(Capture::new("a", at(0)));
    picker.capture(Capture::new("bb", at(1)));
    picker.capture(Capture::new("ccc", at(2)));

    assert_eq!(texts(&picker), ["ccc"]);

    picker.open_window(at(DAY.as_secs() + 2));
    assert!(entries(&picker).is_empty());
}

#[test]
fn an_expired_oldest_entry_is_dropped_on_capture_even_while_count_and_bytes_fit() {
    let mut picker = Picker::new(&settings_with_limits(3, 4, 1));
    picker.capture(Capture::new("aaaa", at(0)));

    picker.capture(Capture::new("b", at(DAY.as_secs())));
    assert_eq!(texts(&picker), ["b"]);

    picker.capture(Capture::new("c", at(DAY.as_secs() + 1)));
    assert_eq!(texts(&picker), ["c", "b"]);
}

#[test]
fn pinned_capture_examples_hold_under_configured_limits() {
    let mut distinct = Picker::new(&settings_with_limits(10, 1_000, 1));
    distinct.capture(Capture::new("alpha", at(1)));
    distinct.capture(Capture::new("beta", at(2)));
    distinct.capture(Capture::new("alpha", at(3)));
    assert_eq!(texts(&distinct), ["alpha", "beta", "alpha"]);

    let mut collapsed = Picker::new(&settings_with_limits(10, 1_000, 1));
    collapsed.capture(Capture::new("alpha", at(1)));
    collapsed.capture(Capture::new("alpha", at(2)));
    assert_eq!(texts(&collapsed), ["alpha"]);

    collapsed.capture(Capture::new("alpha ", at(3)));
    assert_eq!(texts(&collapsed), ["alpha ", "alpha"]);
}

#[test]
fn fuzzy_filter_keeps_subsequence_matches_and_breaks_score_ties_by_recency() {
    let mut picker = Picker::new(&settings_with_mode(FilterMode::Fuzzy));
    picker.capture(Capture::new("ab1", at(1)));
    picker.capture(Capture::new("ab2", at(2)));
    picker.capture(Capture::new("ab3", at(3)));
    picker.capture(Capture::new("xyz", at(4)));

    picker.set_query("ab");

    let texts = result_texts(&picker);
    assert_eq!(texts, ["ab3", "ab2", "ab1"]);
}

#[test]
fn substring_filter_keeps_case_folded_contiguous_matches_in_recency_order() {
    let mut picker = Picker::new(&settings_with_mode(FilterMode::Substring));
    picker.capture(Capture::new("AbX", at(1)));
    picker.capture(Capture::new("zzabzz", at(2)));
    picker.capture(Capture::new("AB", at(3)));
    picker.capture(Capture::new("axby", at(4)));

    picker.set_query("ab");

    let texts = result_texts(&picker);
    assert_eq!(texts, ["AB", "zzabzz", "AbX"]);
}

#[test]
fn empty_or_whitespace_query_shows_the_whole_history_in_recency_order() {
    let mut picker = Picker::new(&settings_with_mode(FilterMode::Fuzzy));
    picker.capture(Capture::new("alpha", at(1)));
    picker.capture(Capture::new("beta", at(2)));
    picker.capture(Capture::new("gamma", at(3)));

    picker.set_query(" \t ");

    let texts = result_texts(&picker);
    assert_eq!(texts, ["gamma", "beta", "alpha"]);
    assert!(picker.results().all(|result| result.ranges().is_empty()));
}

#[test]
fn result_count_and_rank_lookup_agree_with_the_results_iterator() {
    let picker = picker_with(&["alpha", "beta", "gamma"]);

    assert_eq!(picker.result_count(), 3);
    assert_eq!(result_texts(&picker), ["gamma", "beta", "alpha"]);
    for (rank, expected) in result_texts(&picker).into_iter().enumerate() {
        let result = picker.result_at(rank).expect("a result at a rank");
        assert_eq!(result.display_text(), expected, "rank {rank}");
        assert_eq!(
            result.id(),
            picker.results().nth(rank).expect("the same result").id()
        );
    }
}

#[test]
fn a_rank_past_the_last_result_has_no_result() {
    let picker = picker_with(&["alpha"]);

    assert_eq!(picker.result_count(), 1);
    assert!(picker.result_at(0).is_some());
    assert!(picker.result_at(1).is_none());
    assert!(picker.result_at(usize::MAX).is_none());
}

#[test]
fn two_results_held_at_once_each_expose_their_own_match_ranges() {
    let mut picker = Picker::new(&settings_with_mode(FilterMode::Substring));
    picker.capture(Capture::new("foo bar", at(1)));
    picker.capture(Capture::new("bazfoo", at(2)));
    picker.set_query("foo");

    let newest = picker.result_at(0).expect("a result at rank 0");
    let oldest = picker.result_at(1).expect("a result at rank 1");

    assert_eq!(newest.display_text(), "bazfoo");
    assert_eq!(oldest.display_text(), "foo bar");
    assert_eq!(newest.ranges(), &[MatchRange { start: 3, end: 6 }]);
    assert_eq!(oldest.ranges(), &[MatchRange { start: 0, end: 3 }]);

    for (rank, walked) in picker.results().enumerate() {
        let held = picker.result_at(rank).expect("a result at the rank");
        assert_eq!(held.id(), walked.id(), "rank {rank}");
        assert_eq!(held.ranges(), walked.ranges(), "rank {rank}");
    }
}

#[test]
fn a_result_clone_keeps_its_id_text_and_ranges() {
    let mut picker = Picker::new(&settings_with_mode(FilterMode::Substring));
    picker.capture(Capture::new("foo bar", at(1)));
    picker.set_query("bar");

    let original = picker.highlighted().expect("the only entry matches");
    let (id, text, ranges) = (
        original.id(),
        original.display_text().to_owned(),
        original.ranges().to_vec(),
    );

    let clone = original.clone();
    drop(original);

    assert_eq!(clone.id(), id);
    assert_eq!(clone.display_text(), text);
    assert_eq!(clone.ranges(), ranges.as_slice());
    assert_eq!(clone.ranges(), &[MatchRange { start: 4, end: 7 }]);
}

#[test]
fn an_unmatched_query_has_no_count_and_no_result_at_any_rank() {
    let mut picker = picker_with(&["alpha", "beta"]);

    picker.set_query("zzz");

    assert_eq!(picker.result_count(), 0);
    assert!(picker.results().next().is_none());
    assert!(picker.result_at(0).is_none());
}

#[test]
fn substring_positions_mark_the_contiguous_match() {
    let mut picker = Picker::new(&settings_with_mode(FilterMode::Substring));
    picker.capture(Capture::new("foo AB bar", at(1)));

    picker.set_query("ab");

    let ranges = result_ranges(&picker);
    assert_eq!(ranges[0], [MatchRange { start: 4, end: 6 }]);
}

#[test]
fn fuzzy_query_is_one_literal_needle_with_significant_spaces() {
    let mut picker = Picker::new(&settings_with_mode(FilterMode::Fuzzy));
    picker.capture(Capture::new("bar foo", at(1)));
    picker.capture(Capture::new("foobar", at(2)));
    picker.capture(Capture::new("foo bar", at(3)));

    picker.set_query("foo bar");

    let texts = result_texts(&picker);
    assert_eq!(texts, ["foo bar"]);
}

#[test]
fn a_non_ascii_query_with_spaces_is_still_one_literal_needle() {
    let mut picker = Picker::new(&settings_with_mode(FilterMode::Fuzzy));
    picker.capture(Capture::new("au café lait", at(1)));
    picker.capture(Capture::new("café au lait", at(2)));

    picker.set_query("café au");

    let texts = result_texts(&picker);
    assert_eq!(texts, ["café au lait"]);
}

#[test]
fn fuzzy_filter_ranks_by_score_before_recency() {
    let mut picker = Picker::new(&settings_with_mode(FilterMode::Fuzzy));
    picker.capture(Capture::new("zzab", at(1)));
    picker.capture(Capture::new("ab", at(2)));

    picker.set_query("ab");

    let texts = result_texts(&picker);
    assert_eq!(texts, ["ab", "zzab"]);
}

#[test]
fn both_modes_ignore_case_even_when_the_query_has_capitals() {
    let mut fuzzy = Picker::new(&settings_with_mode(FilterMode::Fuzzy));
    fuzzy.capture(Capture::new("Foo Bar", at(1)));
    fuzzy.capture(Capture::new("foo BAR", at(2)));
    fuzzy.set_query("fOO bAr");
    let fuzzy_texts = result_texts(&fuzzy);
    assert_eq!(fuzzy_texts, ["foo BAR", "Foo Bar"]);

    let mut substring = Picker::new(&settings_with_mode(FilterMode::Substring));
    substring.capture(Capture::new("Foo Bar", at(1)));
    substring.capture(Capture::new("foo BAR", at(2)));
    substring.set_query("fOO bAr");
    let substring_texts = result_texts(&substring);
    assert_eq!(substring_texts, ["foo BAR", "Foo Bar"]);
}

#[test]
fn matching_does_not_apply_smart_unicode_normalisation() {
    let mut picker = Picker::new(&settings_with_mode(FilterMode::Fuzzy));
    picker.capture(Capture::new("e\u{301}", at(1)));
    picker.capture(Capture::new("\u{e9}", at(2)));

    picker.set_query("\u{e9}");

    let texts = result_texts(&picker);
    assert_eq!(texts, ["\u{e9}"]);
}

#[test]
fn ascii_and_non_ascii_entries_with_equivalent_text_expose_the_same_match_ranges() {
    // Each non-ASCII variant only adds non-ASCII text outside the match, so
    // it takes the non-ASCII path while the matched text and every byte
    // offset before it stay identical. Both modes must agree, because the
    // ASCII fast path is a Fuzzy concern first and a Substring one second.
    // The paths agree while an Entry has no more matches than the 32-Match
    // cap; past the cap each keeps the same number but may keep a different
    // subset, because the ASCII and Unicode single-character passes rank
    // boundary bonuses differently.
    let ranges_for = |mode: FilterMode, text: &str, query: &str| {
        let mut picker = Picker::new(&settings_with_mode(mode));
        picker.capture(Capture::new(text, at(1)));
        picker.set_query(query);

        let highlighted = picker.highlighted().expect("the only entry matches");
        assert_eq!(highlighted.display_text(), text, "{text:?}");
        assert_eq!(result_texts(&picker), [text], "{text:?}");
        assert_eq!(
            result_ranges(&picker),
            [highlighted.ranges().to_vec()],
            "{text:?}"
        );
        highlighted.ranges().to_vec()
    };

    for (ascii, non_ascii, query, expected) in [
        (
            "foo bar baz",
            "foo bar baz😀",
            "bar",
            &[MatchRange { start: 4, end: 7 }][..],
        ),
        (
            "foo BAR baz",
            "foo BAR baz😀",
            "BAR",
            &[MatchRange { start: 4, end: 7 }][..],
        ),
        (
            "alpha beta gamma",
            "alpha beta gamma café",
            "gamma",
            &[MatchRange { start: 11, end: 16 }][..],
        ),
        (
            "x=1; y=2",
            "x=1; y=2🎉",
            "y",
            &[MatchRange { start: 5, end: 6 }][..],
        ),
    ] {
        for mode in [FilterMode::Fuzzy, FilterMode::Substring] {
            let ascii_ranges = ranges_for(mode, ascii, query);
            assert_eq!(ascii_ranges, expected, "{mode:?}: {ascii:?} for {query:?}");

            let non_ascii_ranges = ranges_for(mode, non_ascii, query);
            assert_eq!(
                non_ascii_ranges, expected,
                "{mode:?}: {non_ascii:?} for {query:?}"
            );
            assert_eq!(
                non_ascii_ranges, ascii_ranges,
                "{mode:?}: {non_ascii:?} against {ascii:?}"
            );
        }
    }
}

#[test]
fn non_ascii_entries_map_matches_to_byte_offsets() {
    // Every expectation is the UTF-8 byte span of the matched text, so a
    // non-ASCII prefix shifts it by the prefix's byte length. Both modes use
    // the same grapheme index space, so both must report the same bytes.
    for (text, query, expected) in [
        // "café" is 5 bytes, plus a space, so "au" starts at byte 6.
        ("café au lait", "au", MatchRange { start: 6, end: 8 }),
        // Three 3-byte CJK characters, a space, so "test" starts at byte 10.
        ("日本語 test", "test", MatchRange { start: 10, end: 14 }),
        // "e" plus U+0301 is one 3-byte grapheme, so "clair" starts at byte 3.
        ("e\u{301}clair", "clair", MatchRange { start: 3, end: 8 }),
        // "foo" is 3 bytes and U+1F600 is 4, so "bar" starts at byte 7.
        ("foo😀bar", "bar", MatchRange { start: 7, end: 10 }),
    ] {
        for mode in [FilterMode::Fuzzy, FilterMode::Substring] {
            let mut picker = Picker::new(&settings_with_mode(mode));
            picker.capture(Capture::new(text, at(1)));
            picker.set_query(query);

            let highlighted = picker.highlighted().expect("the only entry matches");
            assert_eq!(
                highlighted.ranges(),
                &[expected],
                "{mode:?}: {text:?} for {query:?}"
            );
            assert_eq!(
                result_ranges(&picker),
                [highlighted.ranges().to_vec()],
                "{mode:?}: {text:?} for {query:?}"
            );
        }
    }
}

#[test]
fn match_positions_cover_whole_graphemes_in_crlf_normalised_text() {
    let mut picker = Picker::new(&settings_with_mode(FilterMode::Fuzzy));
    picker.capture(Capture::new("foo\r\nbar😀baz", at(1)));

    picker.set_query("bar");
    assert_eq!(result_texts(&picker)[0], "foo\nbar😀baz");
    assert_eq!(result_ranges(&picker)[0], [MatchRange { start: 4, end: 7 }]);

    picker.set_query("😀");
    assert_eq!(
        result_ranges(&picker)[0],
        [MatchRange { start: 7, end: 11 }]
    );
}

#[test]
fn a_residual_crlf_grapheme_is_never_split() {
    // "a\r\r\nb" normalises to "a\r\nb", where "\r\n" is still one grapheme.
    for mode in [FilterMode::Fuzzy, FilterMode::Substring] {
        let mut picker = Picker::new(&settings_with_mode(mode));
        picker.capture(Capture::new("a\r\r\nb", at(1)));
        picker.set_query("a\r");

        let highlighted = picker.highlighted().expect("the only entry matches");
        assert_eq!(highlighted.display_text(), "a\r\nb", "{mode:?}");
        assert_eq!(
            highlighted.ranges(),
            &[MatchRange { start: 0, end: 3 }],
            "{mode:?}"
        );
    }
}

#[test]
fn a_match_on_a_decomposed_character_bolds_the_whole_grapheme() {
    let mut picker = Picker::new(&settings_with_mode(FilterMode::Fuzzy));
    picker.capture(Capture::new("e\u{301}clair", at(1)));

    picker.set_query("e");

    assert_eq!(result_ranges(&picker)[0], [MatchRange { start: 0, end: 3 }]);
}

#[test]
fn fuzzy_positions_map_a_matched_grapheme_to_its_byte_span() {
    // "e\u{301}" is one grapheme covering bytes 0..3, so the fourth grapheme
    // 'a' starts at byte 5. Matching always uses grapheme ordinals; the
    // rendered range is the matched grapheme's byte span.
    let mut picker = Picker::new(&settings_with_mode(FilterMode::Fuzzy));
    picker.capture(Capture::new("e\u{301}clair", at(1)));

    picker.set_query("a");

    assert_eq!(result_ranges(&picker)[0], [MatchRange { start: 5, end: 6 }]);
}

#[test]
fn substring_bolds_every_occurrence_and_treats_overlaps_as_one_match() {
    let mut picker = Picker::new(&settings_with_mode(FilterMode::Substring));
    picker.capture(Capture::new("foo AB bar AB baz", at(1)));
    picker.capture(Capture::new("aaa", at(2)));

    picker.set_query("ab");
    assert_eq!(
        result_ranges(&picker)[0],
        [
            MatchRange { start: 4, end: 6 },
            MatchRange { start: 11, end: 13 },
        ]
    );

    picker.set_query("aa");
    assert_eq!(result_ranges(&picker)[0], [MatchRange { start: 0, end: 2 }]);
}

#[test]
fn fuzzy_bolds_every_occurrence_of_the_query() {
    let mut picker = Picker::new(&settings_with_mode(FilterMode::Fuzzy));
    picker.capture(Capture::new("cat catXXXcat", at(1)));

    picker.set_query("cat");

    assert_eq!(
        result_ranges(&picker)[0],
        [
            MatchRange { start: 0, end: 3 },
            MatchRange { start: 4, end: 7 },
            MatchRange { start: 10, end: 13 },
        ]
    );
}

#[test]
fn both_modes_cap_the_matches_recorded_for_one_entry() {
    let mut fuzzy = Picker::new(&settings_with_mode(FilterMode::Fuzzy));
    fuzzy.capture(Capture::new("cat ".repeat(40), at(1)));
    fuzzy.set_query("cat");
    assert_eq!(result_ranges(&fuzzy)[0].len(), 32);

    let mut substring = Picker::new(&settings_with_mode(FilterMode::Substring));
    substring.capture(Capture::new("cat ".repeat(40), at(1)));
    substring.set_query("cat");
    assert_eq!(result_ranges(&substring)[0].len(), 32);
}

#[test]
fn toggling_mode_preserves_the_query_and_reruns_the_search_from_scratch() {
    let mut picker = Picker::new(&settings_with_mode(FilterMode::Fuzzy));
    picker.capture(Capture::new("ab", at(1)));
    picker.capture(Capture::new("zzab", at(2)));

    picker.set_query("ab");
    let texts = result_texts(&picker);
    assert_eq!(texts, ["ab", "zzab"]);

    assert_eq!(picker.toggle_mode(), FilterMode::Substring);
    assert_eq!(picker.mode(), FilterMode::Substring);
    let texts = result_texts(&picker);
    assert_eq!(texts, ["zzab", "ab"]);

    assert_eq!(picker.toggle_mode(), FilterMode::Fuzzy);
    assert_eq!(picker.mode(), FilterMode::Fuzzy);
    let texts = result_texts(&picker);
    assert_eq!(texts, ["ab", "zzab"]);
}

#[test]
fn query_edits_and_mode_toggles_reset_the_highlight_and_navigation_clamps() {
    let mut picker = Picker::new(&settings_with_mode(FilterMode::Fuzzy));
    picker.capture(Capture::new("ab1", at(1)));
    picker.capture(Capture::new("ab2", at(2)));

    picker.set_query("ab");
    assert_eq!(picker.highlight(), Some(0));
    assert_eq!(highlighted_text(&picker), Some("ab2"));

    picker.highlight_rank(1);
    assert_eq!(picker.highlight(), Some(1));
    picker.highlight_rank(99);
    assert_eq!(picker.highlight(), Some(1));

    picker.set_query("b");
    assert_eq!(picker.highlight(), Some(0));
    picker.highlight_rank(1);
    picker.toggle_mode();
    assert_eq!(picker.highlight(), Some(0));

    picker.set_query("absent");
    assert!(picker.results().next().is_none());
    assert_eq!(picker.highlight(), None);
    assert!(picker.highlighted().is_none());
    picker.highlight_rank(5);
    assert_eq!(picker.highlight(), None);
}

#[test]
fn a_large_history_filters_within_a_generous_frame_budget() {
    let mut picker = Picker::new(&settings_with_limits(2_000, 1_000_000, 1));
    for index in 0..1_000 {
        picker.capture(Capture::new(
            format!("entry {index:04} alpha beta gamma filler text for the haystack"),
            at(index + 1),
        ));
    }

    let started = Instant::now();
    picker.set_query("alpha gamma");
    let mut painted = 0usize;
    for offset in 0..40 {
        let result = picker
            .result_at(400 + offset)
            .expect("a result inside the painted viewport");
        painted = painted.wrapping_add(result.ranges().len());
    }
    black_box(painted);
    let elapsed = started.elapsed();

    assert_eq!(picker.result_count(), 1_000);
    // `match_list` blocks the calling thread, so its cost must stay small
    // enough for a typical history to fit a frame. This budget test runs
    // 1,000 entries — ten times the default cap — with a generous 500 ms
    // ceiling (0.5 ms per entry at the ceiling). The measurement now includes
    // painting one 40-row viewport starting at rank 400, so it covers the
    // ranges a frame renders as well as the query run. The bound is loose
    // because debug builds and CI vary, but it still catches an accidental
    // quadratic or alloc-per-entry regression.
    assert!(
        elapsed < Duration::from_millis(500),
        "matching and painting 1,000 entries took {elapsed:?}"
    );
}

#[test]
fn a_result_beyond_the_first_viewport_exposes_its_match_ranges() {
    let mut picker = Picker::new(&settings_with_mode(FilterMode::Substring));
    for index in 0..120 {
        picker.capture(Capture::new(
            format!("entry {index:03} alpha"),
            at(index + 1),
        ));
    }
    picker.set_query("alpha");

    assert_eq!(picker.result_count(), 120);
    let expected = [MatchRange { start: 10, end: 15 }];
    let far = picker
        .result_at(90)
        .expect("a result beyond the first viewport");
    assert_eq!(far.display_text(), "entry 029 alpha");
    assert_eq!(far.ranges(), expected);

    let walked = picker.results().nth(90).expect("the same result in a walk");
    assert_eq!(walked.id(), far.id());
    assert_eq!(walked.display_text(), far.display_text());
    assert_eq!(walked.ranges(), far.ranges());

    let far_id = far.id();
    picker.highlight_rank(90);
    let highlighted = picker.highlighted().expect("the highlighted result");
    assert_eq!(highlighted.id(), far_id);
    assert_eq!(highlighted.ranges(), expected);
}

#[test]
fn ranges_requested_for_any_rank_match_a_full_walk() {
    let mut picker = Picker::new(&settings_with_mode(FilterMode::Substring));
    for index in 0..60 {
        picker.capture(Capture::new(
            format!("entry {index:03} alpha"),
            at(index + 1),
        ));
    }
    picker.set_query("alpha");

    let requested = [0, 1, 2, 3, 45]
        .into_iter()
        .map(|rank| {
            let result = picker.result_at(rank).expect("a requested result");
            (
                rank,
                result.id(),
                result.display_text().to_owned(),
                result.ranges().to_vec(),
            )
        })
        .collect::<Vec<_>>();

    let walked = result_snapshot(&picker);
    for (rank, id, text, ranges) in requested {
        let (walked_id, walked_text, walked_ranges) = &walked[rank];
        assert_eq!(id, *walked_id, "rank {rank}");
        assert_eq!(text, *walked_text, "rank {rank}");
        assert_eq!(ranges, *walked_ranges, "rank {rank}");
    }
}

#[test]
fn a_query_change_recomputes_the_match_ranges() {
    let texts = ["ab ab", "zzab", "a b", "alpha beta", "cab"];
    let rows = |picker: &Picker| {
        picker
            .results()
            .map(|result| (result.display_text().to_owned(), result.ranges().to_vec()))
            .collect::<Vec<_>>()
    };
    let fresh = |query: &str| {
        let mut picker = Picker::new(&settings_with_mode(FilterMode::Substring));
        for (index, text) in texts.iter().enumerate() {
            picker.capture(Capture::new(*text, at(index as u64 + 1)));
        }
        picker.set_query(query);
        rows(&picker)
    };
    let expected_ab = fresh("ab");
    let expected_a = fresh("a");
    assert_ne!(
        expected_ab, expected_a,
        "the two queries must expose different results and ranges"
    );

    let mut picker = Picker::new(&settings_with_mode(FilterMode::Substring));
    for (index, text) in texts.iter().enumerate() {
        picker.capture(Capture::new(*text, at(index as u64 + 1)));
    }
    picker.set_query("ab");
    assert_eq!(result_ranges(&picker).len(), picker.result_count());
    assert_eq!(rows(&picker), expected_ab);
    let ab_ids = picker
        .results()
        .map(|result| result.id())
        .collect::<Vec<_>>();

    picker.set_query("a");
    assert_eq!(rows(&picker), expected_a);

    picker.set_query("ab");
    assert_eq!(rows(&picker), expected_ab);
    assert_eq!(
        picker
            .results()
            .map(|result| result.id())
            .collect::<Vec<_>>(),
        ab_ids,
        "a query round trip keeps the same results"
    );
}

#[test]
fn a_mode_change_recomputes_the_match_ranges() {
    let mut picker = Picker::new(&settings_with_mode(FilterMode::Substring));
    picker.capture(Capture::new("ab a-b", at(1)));
    picker.set_query("ab");

    let substring = picker.result_at(0).expect("the only result");
    assert_eq!(substring.ranges(), &[MatchRange { start: 0, end: 2 }]);
    drop(substring);

    assert_eq!(picker.toggle_mode(), FilterMode::Fuzzy);
    let fuzzy = picker.result_at(0).expect("the only result");
    assert_eq!(
        fuzzy.ranges(),
        &[
            MatchRange { start: 0, end: 2 },
            MatchRange { start: 3, end: 4 },
            MatchRange { start: 5, end: 6 },
        ]
    );
}

#[test]
fn a_history_change_recomputes_the_match_ranges() {
    let mut picker = Picker::new(&settings_with_mode(FilterMode::Substring));
    picker.capture(Capture::new("zzab", at(1)));
    picker.set_query("ab");

    let before = picker.result_at(0).expect("the only result");
    assert_eq!(before.display_text(), "zzab");
    assert_eq!(before.ranges(), &[MatchRange { start: 2, end: 4 }]);
    drop(before);

    picker.capture(Capture::new("ab", at(2)));

    let newest = picker.result_at(0).expect("the newest result");
    assert_eq!(newest.display_text(), "ab");
    assert_eq!(newest.ranges(), &[MatchRange { start: 0, end: 2 }]);

    let older = picker.result_at(1).expect("the older result");
    assert_eq!(older.display_text(), "zzab");
    assert_eq!(older.ranges(), &[MatchRange { start: 2, end: 4 }]);
}

#[test]
fn a_huge_entry_exposes_matches_bounded_by_its_byte_budget() {
    // Each haystack is one separated single-character match per two bytes, so
    // every pass records a separate Match instead of one long run. The counts
    // follow the per-row byte budget: a row up to 64 KiB keeps 32 Matches, and
    // a bigger row keeps as many as 2 MiB divided by its bytes allows, never
    // fewer than one.
    let settings = Settings {
        max_entries: 10,
        ..Settings::default()
    };
    for (bytes, expected) in [
        (65_536, 32),
        (65_538, 31),
        (1_048_576, 2),
        (1_048_578, 1),
        (2_097_150, 1),
        (2_097_152, 1),
        (10_485_760, 1),
    ] {
        let mut picker = Picker::new(&settings);
        picker.capture(Capture::new("a ".repeat(bytes / 2), at(1)));
        picker.set_query("a");

        assert_eq!(picker.result_count(), 1, "{bytes} B row");
        assert_eq!(picker.highlight(), Some(0), "{bytes} B row");
        let result = picker.result_at(0).expect("the only result matches");
        let highlighted = picker.highlighted().expect("the highlighted result");
        assert_eq!(highlighted.ranges(), result.ranges(), "{bytes} B row");
        assert_eq!(result.ranges().len(), expected, "{bytes} B row");
    }
}

#[test]
fn result_count_order_and_highlight_ignore_which_rows_were_requested() {
    let texts = (0..80)
        .map(|index| format!("entry {index:03} alpha"))
        .chain(["unrelated", "also unrelated", "still unrelated"].map(str::to_owned))
        .collect::<Vec<_>>();
    let build = || {
        let mut picker = Picker::new(&settings_with_mode(FilterMode::Substring));
        for (index, text) in texts.iter().enumerate() {
            picker.capture(Capture::new(text.as_str(), at(index as u64 + 1)));
        }
        picker.set_query("alpha");
        picker
    };

    let requested = build();

    // The count and the Highlighted entry are read before any result, so they
    // cannot depend on a row's ranges having been computed.
    let untouched_count = requested.result_count();
    let untouched_highlight = requested.highlight();

    // Walking every row, back to front, must leave the count, the order and the
    // Highlighted entry exactly as they were, and yield the same rows in the
    // same order as a forward walk.
    let forward = result_snapshot(&requested);
    for rank in (0..requested.result_count()).rev() {
        let result = requested.result_at(rank).expect("a result");
        black_box(result.ranges().len());
    }
    assert_eq!(requested.result_count(), untouched_count);
    assert_eq!(requested.highlight(), untouched_highlight);
    assert_eq!(requested.highlight(), Some(0));
    assert_eq!(result_snapshot(&requested), forward);

    // A second Picker over the same History produces the same rows, count and
    // Highlighted entry. Ids are per Picker, so the rows are compared by their
    // Display text and ranges.
    let rows = |picker: &Picker| {
        picker
            .results()
            .map(|result| (result.display_text().to_owned(), result.ranges().to_vec()))
            .collect::<Vec<_>>()
    };
    let other = build();
    assert_eq!(other.result_count(), untouched_count);
    assert_eq!(other.highlight(), untouched_highlight);
    assert_eq!(rows(&other), rows(&requested));
}

#[test]
fn history_starts_empty_and_is_not_shared_between_instances() {
    let configured = settings_with_limits(10, 1_000, 1);
    let first = Picker::new(&configured);
    assert!(entries(&first).is_empty());
    assert!(entries(&Picker::new(&Settings::default())).is_empty());

    let mut used = Picker::new(&configured);
    used.capture(Capture::new("alpha", at(1)));
    assert_eq!(texts(&used), ["alpha"]);
    assert!(entries(&Picker::new(&configured)).is_empty());
}

#[test]
fn moving_the_highlight_clamps_at_both_ends_without_wrapping() {
    let mut picker = picker_with(&["one", "two", "three"]);

    assert_eq!(picker.highlight(), Some(0));
    picker.move_highlight(Navigation::Previous, 1);
    assert_eq!(picker.highlight(), Some(0), "Up clamps at the first result");

    for expected in [1, 2] {
        picker.move_highlight(Navigation::Next, 1);
        assert_eq!(picker.highlight(), Some(expected));
    }
    picker.move_highlight(Navigation::Next, 1);
    assert_eq!(
        picker.highlight(),
        Some(2),
        "Down clamps at the last result"
    );

    assert_eq!(picker.results().count(), 3);
}

#[test]
fn paging_moves_the_highlight_by_page_size_without_rerunning_the_filter() {
    let mut picker = picker_with(&["a", "b", "c", "d", "e", "f", "g"]);
    picker.set_query(" ");
    let snapshot = |picker: &Picker| {
        picker
            .results()
            .map(|result| (result.display_text().to_owned(), result.ranges().to_vec()))
            .collect::<Vec<_>>()
    };
    let results = snapshot(&picker);

    for expected in [3, 6, 6] {
        picker.move_highlight(Navigation::PageDown, 3);
        assert_eq!(picker.highlight(), Some(expected));
    }
    for expected in [3, 0, 0] {
        picker.move_highlight(Navigation::PageUp, 3);
        assert_eq!(picker.highlight(), Some(expected));
    }

    assert_eq!(snapshot(&picker), results);
}

#[test]
fn a_query_change_resets_the_highlight() {
    let mut picker = picker_with(&["alpha", "beta", "gamma"]);
    picker.highlight_rank(2);
    assert_eq!(picker.highlight(), Some(2));

    picker.set_query("a");

    assert_eq!(
        picker.highlight(),
        Some(0),
        "a query change resets the highlight"
    );
}

#[test]
fn an_unchanged_query_leaves_the_results_and_highlight_untouched() {
    let mut picker = picker_with(&["alpha", "beta"]);
    picker.set_query("a");
    picker.highlight_rank(1);
    let results = result_snapshot(&picker);
    let highlight = picker.highlight();

    picker.set_query("a");

    assert_eq!(result_snapshot(&picker), results);
    assert_eq!(picker.highlight(), highlight);
}

#[test]
fn without_a_highlighted_entry_navigation_and_selection_are_no_ops() {
    let mut picker = Picker::new(&Settings::default());
    assert!(picker.results().next().is_none());
    assert_eq!(picker.highlight(), None);
    assert!(picker.highlighted().is_none());

    for navigation in [
        Navigation::Previous,
        Navigation::Next,
        Navigation::PageUp,
        Navigation::PageDown,
    ] {
        picker.move_highlight(navigation, 3);
    }
    assert!(picker.request_selection().is_none());

    assert!(picker.results().next().is_none());
    assert_eq!(picker.highlight(), None);
}

#[test]
fn selecting_a_view_only_entry_is_refused_and_changes_nothing() {
    let mut picker = Picker::new(&settings_with_mode(FilterMode::Substring));
    picker.capture(Capture::new("one", at(1)));
    picker.capture(Capture::new("two", at(2)));
    picker.capture(Capture::from_content(view_only_content(), at(3)));
    picker.set_query("o");
    assert_eq!(
        highlighted_text(&picker),
        Some(VIEW_ONLY_TEXT),
        "the View-only entry is first and highlighted"
    );

    let before = result_snapshot(&picker);
    let before_recencies = recencies(&picker);
    let before_highlight = picker.highlight();

    assert!(picker.request_selection().is_none());

    assert_eq!(result_snapshot(&picker), before);
    assert_eq!(recencies(&picker), before_recencies);
    assert_eq!(picker.highlight(), before_highlight);
    assert!(
        picker.results().all(|result| !result.ranges().is_empty()),
        "the query still filters"
    );
    assert!(
        texts(&picker).contains(&VIEW_ONLY_TEXT),
        "the View-only entry is not removed"
    );

    // A second pass through the window-open and selection path is refused too,
    // so the first refusal did not stage an accidental promotion.
    picker.open_window(at(4));
    assert_eq!(highlighted_text(&picker), Some(VIEW_ONLY_TEXT));
    assert!(picker.request_selection().is_none());

    assert_eq!(result_snapshot(&picker), before);
    assert_eq!(recencies(&picker), before_recencies);
    assert_eq!(picker.highlight(), Some(0));
    assert_eq!(picker.result_count(), 3);
}

#[test]
fn navigation_still_lands_on_a_view_only_entry_and_only_selection_is_refused() {
    let mut picker = Picker::new(&Settings::default());
    picker.capture(Capture::new("one", at(1)));
    picker.capture(Capture::from_content(view_only_content(), at(2)));
    picker.capture(Capture::new("two", at(3)));
    picker.open_window(at(4));

    picker.move_highlight(Navigation::Next, 1);
    assert_eq!(highlighted_text(&picker), Some(VIEW_ONLY_TEXT));
    assert!(picker.request_selection().is_none(), "selection is refused");

    picker.move_highlight(Navigation::Next, 1);
    assert_eq!(highlighted_text(&picker), Some("one"));
    let request = picker.request_selection().expect("a restorable entry");
    let promoted = picker
        .complete_selection(&request, RestoreOutcome::Accepted, at(6))
        .expect("a restorable entry");
    assert_eq!(promoted.content().display_text(), "one");
}

#[test]
fn a_capture_while_open_keeps_the_highlighted_entry_at_its_new_rank() {
    let mut picker = picker_with(&["alpha", "beta", "gamma"]);
    picker.highlight_rank(1);
    assert_eq!(highlighted_text(&picker), Some("beta"));

    picker.capture(Capture::new("delta", at(4)));

    assert_eq!(picker.highlight(), Some(2));
    assert_eq!(highlighted_text(&picker), Some("beta"));
}

#[test]
fn a_rejected_capture_leaves_the_results_and_highlight_untouched() {
    for (rejected, reason) in [("", "empty"), ("three", "a duplicate of the head")] {
        let mut picker = picker_filtered_by_o(ClearFilterField::Always);
        let results = result_snapshot(&picker);
        let count = picker.result_count();
        assert_eq!(picker.highlight(), Some(1), "{reason}");

        picker.capture(Capture::new(rejected, at(4)));

        assert_eq!(picker.result_count(), count, "{reason}");
        assert_eq!(result_snapshot(&picker), results, "{reason}");
        assert_eq!(picker.highlight(), Some(1), "{reason}");
        assert_eq!(highlighted_text(&picker), Some("one"), "{reason}");
    }
}

#[test]
fn a_capture_that_evicts_the_highlighted_entry_falls_back_to_the_first_result() {
    let mut picker = Picker::new(&settings_with_limits(3, 1_000, 1));
    picker.capture(Capture::new("alpha", at(1)));
    picker.capture(Capture::new("beta", at(2)));
    picker.capture(Capture::new("gamma", at(3)));
    picker.highlight_rank(2);
    assert_eq!(highlighted_text(&picker), Some("alpha"));

    picker.capture(Capture::new("delta", at(4)));

    assert_eq!(texts(&picker), ["delta", "gamma", "beta"]);
    assert_eq!(picker.highlight(), Some(0));
    assert_eq!(highlighted_text(&picker), Some("delta"));
}

#[test]
fn applying_a_tighter_limit_keeps_a_surviving_highlighted_entry() {
    let mut picker = Picker::new(&settings_with_limits(10, 1_000, 1));
    for (index, text) in ["alpha", "beta", "gamma", "delta"].into_iter().enumerate() {
        picker.capture(Capture::new(text, at(index as u64 + 1)));
    }
    picker.highlight_rank(1);
    assert_eq!(highlighted_text(&picker), Some("gamma"));

    picker.apply_settings(&settings_with_limits(2, 1_000, 1), at(5));

    assert_eq!(texts(&picker), ["delta", "gamma"]);
    assert_eq!(picker.highlight(), Some(1));
    assert_eq!(highlighted_text(&picker), Some("gamma"));
}

#[test]
fn applying_a_changed_mode_resets_the_highlight_and_unchanged_settings_are_a_no_op() {
    let settings = settings_with_limits(10, 1_000, 1);
    let mut picker = Picker::new(&settings);
    picker.capture(Capture::new("ab", at(1)));
    picker.capture(Capture::new("zzab", at(2)));
    picker.set_query("ab");
    picker.highlight_rank(1);
    assert_eq!(result_texts(&picker), ["ab", "zzab"]);

    // Enforcing at this time would expire both Entries.
    picker.apply_settings(&settings, at(2 + DAY.as_secs()));
    assert_eq!(picker.mode(), FilterMode::Fuzzy);
    assert_eq!(result_texts(&picker), ["ab", "zzab"]);
    assert_eq!(picker.highlight(), Some(1));

    let substring = Settings {
        filter_mode: FilterMode::Substring,
        ..settings
    };
    picker.apply_settings(&substring, at(3));
    assert_eq!(picker.mode(), FilterMode::Substring);
    assert_eq!(result_texts(&picker), ["zzab", "ab"]);
    assert_eq!(picker.highlight(), Some(0));
}

#[test]
fn setting_the_same_query_keeps_the_highlight() {
    let mut picker = picker_with(&["ab1", "ab2"]);
    picker.set_query("ab");
    picker.highlight_rank(1);

    picker.set_query("ab");

    assert_eq!(picker.highlight(), Some(1));
    assert_eq!(highlighted_text(&picker), Some("ab1"));
}

#[test]
fn opening_the_window_resets_the_highlight_to_the_first_result() {
    let mut picker = Picker::new(&settings_with_limits(10, 1_000, 1));
    picker.capture(Capture::new("ab1", at(1)));
    picker.capture(Capture::new("ab2", at(2)));
    picker.capture(Capture::new("ab3", at(3)));
    picker.capture(Capture::new("xyz", at(4)));
    picker.set_query("ab");
    picker.highlight_rank(1);
    assert_eq!(highlighted_text(&picker), Some("ab2"));

    picker.open_window(at(1 + DAY.as_secs()));

    assert_eq!(
        result_texts(&picker),
        ["ab3", "ab2"],
        "query kept, limits enforced"
    );
    assert_eq!(picker.highlight(), Some(0));
    assert_eq!(highlighted_text(&picker), Some("ab3"));
}

#[test]
fn after_a_selection_the_promoted_entry_is_first_and_results_agree_with_their_entries() {
    let mut picker = picker_with(&["alpha", "beta", "gamma"]);
    picker.highlight_rank(2);

    let request = picker.request_selection().expect("a highlighted entry");
    let promoted = picker
        .complete_selection(&request, RestoreOutcome::Accepted, at(9))
        .expect("a highlighted entry");

    assert_eq!(promoted.content().display_text(), "alpha");
    assert_eq!(result_texts(&picker), ["alpha", "gamma", "beta"]);
    assert_eq!(entries(&picker)[0].recency(), at(9));
    for result in picker.results() {
        assert_eq!(result.entry().display_text(), result.display_text());
    }
}

#[test]
fn selection_clears_the_query_and_highlights_the_chosen_entry_first() {
    let mut picker = Picker::new(&settings_with_mode(FilterMode::Substring));
    for (index, text) in ["one", "two", "three"].into_iter().enumerate() {
        picker.capture(Capture::new(text, at(index as u64 + 1)));
    }
    picker.set_query("o");
    picker.highlight_rank(1);
    assert_eq!(highlighted_text(&picker), Some("one"));

    let request = picker.request_selection().expect("a highlighted entry");
    let requested_id = request.id();
    let promoted = picker
        .complete_selection(&request, RestoreOutcome::Accepted, at(9))
        .expect("a highlighted entry");

    assert_eq!(promoted.content().display_text(), "one");
    assert_eq!(texts(&picker), ["one", "three", "two"]);
    assert_eq!(result_texts(&picker), ["one", "three", "two"]);
    assert!(picker.results().all(|result| result.ranges().is_empty()));
    assert_eq!(picker.highlight(), Some(0));
    assert_eq!(highlighted_text(&picker), Some("one"));
    assert_eq!(
        picker.highlighted().expect("the promoted result").id(),
        requested_id
    );
}

#[test]
fn closing_the_window_under_always_clears_the_query_and_highlights_the_newest_entry() {
    let mut picker = picker_filtered_by_o(ClearFilterField::Always);
    assert_eq!(result_texts(&picker), ["two", "one"]);
    assert_eq!(highlighted_text(&picker), Some("one"));

    assert!(picker.clears_query_on_close());
    picker.close_window();

    assert_eq!(result_texts(&picker), ["three", "two", "one"]);
    assert!(picker.results().all(|result| result.ranges().is_empty()));
    assert_eq!(picker.highlight(), Some(0));
    assert_eq!(highlighted_text(&picker), Some("three"));
}

#[test]
fn closing_the_window_under_on_selection_keeps_the_query_and_the_highlight() {
    let mut picker = picker_filtered_by_o(ClearFilterField::OnSelection);

    assert!(!picker.clears_query_on_close());
    picker.close_window();

    assert_eq!(result_texts(&picker), ["two", "one"]);
    assert_eq!(picker.highlight(), Some(1));
    assert_eq!(highlighted_text(&picker), Some("one"));
}

#[test]
fn applying_settings_sets_what_closing_the_window_does() {
    let mut picker = picker_filtered_by_o(ClearFilterField::OnSelection);
    let always = Settings {
        filter_mode: FilterMode::Substring,
        ..settings_clearing(ClearFilterField::Always)
    };

    picker.apply_settings(&always, at(4));
    picker.close_window();

    assert_eq!(result_texts(&picker), ["three", "two", "one"]);
    assert_eq!(highlighted_text(&picker), Some("three"));

    picker.set_query("o");
    picker.highlight_rank(1);
    let on_selection = Settings {
        filter_mode: FilterMode::Substring,
        ..settings_clearing(ClearFilterField::OnSelection)
    };

    picker.apply_settings(&on_selection, at(5));
    picker.close_window();

    assert_eq!(result_texts(&picker), ["two", "one"]);
    assert_eq!(highlighted_text(&picker), Some("one"));
}

#[test]
fn changing_the_clear_choice_leaves_the_query_and_the_highlight_alone() {
    let mut picker = picker_filtered_by_o(ClearFilterField::OnSelection);

    picker.set_clear_filter_field(ClearFilterField::Always);

    assert_eq!(result_texts(&picker), ["two", "one"]);
    assert_eq!(picker.highlight(), Some(1));
    assert_eq!(highlighted_text(&picker), Some("one"));
}

#[test]
fn under_always_only_closing_the_window_clears_the_query() {
    let mut picker = picker_filtered_by_o(ClearFilterField::Always);

    picker.open_window(at(4));
    assert_eq!(result_texts(&picker), ["two", "one"]);

    picker.toggle_mode();
    assert_eq!(result_texts(&picker).len(), 2, "the query still filters");

    picker.capture(Capture::new("xyz", at(5)));
    assert_eq!(result_texts(&picker).len(), 2, "the query still filters");

    picker.apply_settings(
        &Settings {
            max_entries: 10,
            ..settings_clearing(ClearFilterField::Always)
        },
        at(6),
    );
    assert_eq!(result_texts(&picker).len(), 2, "the query still filters");

    picker.move_highlight(Navigation::Next, 1);
    assert_eq!(result_texts(&picker).len(), 2, "the query still filters");
}

#[test]
fn a_selection_without_a_highlighted_entry_keeps_the_query() {
    let mut picker = picker_with(&["alpha", "beta"]);
    picker.set_query("zzz");
    assert_eq!(picker.highlight(), None);

    assert!(picker.request_selection().is_none());

    assert!(picker.results().next().is_none(), "the query still filters");
    assert_eq!(picker.highlight(), None);
    picker.set_query("");
    assert_eq!(texts(&picker), ["beta", "alpha"]);
}

/// A standalone Entry captured at a fixed time, for checks on Entry itself.
fn new_entry(text: &str) -> Entry {
    Entry::new(text, at(0))
}

#[test]
fn entry_char_count_counts_codepoints_of_ascii_text() {
    assert_eq!(new_entry("abc").char_count(), 3);
}

#[test]
fn entry_char_count_counts_a_multibyte_character_once() {
    assert_eq!(new_entry("é😀").char_count(), 2);
}

#[test]
fn entry_char_count_counts_a_crlf_as_one_character() {
    assert_eq!(new_entry("a\r\nb").char_count(), 3);
}

#[test]
fn entry_char_count_counts_a_lone_carriage_return_as_an_ordinary_character() {
    assert_eq!(new_entry("a\rb").char_count(), 3);
}

#[test]
fn entry_char_count_counts_adjacent_windows_line_breaks() {
    assert_eq!(new_entry("a\r\n\r\nb").char_count(), 4);
}

#[test]
fn entry_char_count_treats_a_carriage_return_before_a_line_break_as_a_character() {
    assert_eq!(new_entry("a\r\r\nb").char_count(), 4);
}

#[test]
fn entry_char_count_counts_a_trailing_carriage_return_as_a_character() {
    assert_eq!(new_entry("ab\r").char_count(), 3);
}

#[test]
fn entry_char_count_of_an_empty_text_is_zero() {
    assert_eq!(new_entry("").char_count(), 0);
}

#[test]
fn entry_line_count_of_an_empty_text_is_one() {
    assert_eq!(new_entry("").line_count(), 1);
}

#[test]
fn entry_line_count_of_one_line_is_one() {
    assert_eq!(new_entry("ab").line_count(), 1);
}

#[test]
fn entry_line_count_counts_a_crlf_as_one_break() {
    assert_eq!(new_entry("a\r\nb").line_count(), 2);
}

#[test]
fn entry_line_count_does_not_count_a_lone_carriage_return() {
    assert_eq!(new_entry("a\rb").line_count(), 1);
}

#[test]
fn entry_line_count_counts_a_trailing_break_as_an_empty_line() {
    assert_eq!(new_entry("ab\n").line_count(), 2);
}

#[test]
fn entry_line_count_counts_adjacent_breaks() {
    assert_eq!(new_entry("a\n\nb").line_count(), 3);
}

#[test]
fn entry_line_count_of_a_lone_newline_is_two() {
    assert_eq!(new_entry("\n").line_count(), 2);
}

#[test]
fn entry_line_count_counts_adjacent_windows_line_breaks() {
    assert_eq!(new_entry("a\r\n\r\nb").line_count(), 3);
}

#[test]
fn entry_line_count_does_not_count_a_trailing_carriage_return_as_a_break() {
    assert_eq!(new_entry("ab\r").line_count(), 1);
}

#[test]
fn fresh_picker_has_an_empty_history() {
    let picker = Picker::new(&Settings::default());

    assert!(picker.is_history_empty());
}

#[test]
fn storing_a_capture_makes_history_non_empty() {
    let mut picker = Picker::new(&Settings::default());
    picker.capture(Capture::new("alpha", at(1)));

    assert!(!picker.is_history_empty());
}

#[test]
fn history_emptiness_ignores_query_text_filter_mode_and_result_count() {
    let mut empty = Picker::new(&settings_with_mode(FilterMode::Fuzzy));
    assert!(empty.is_history_empty());
    empty.set_query("zzz");
    assert!(empty.is_history_empty());
    empty.toggle_mode();
    assert!(empty.is_history_empty());

    let mut populated = Picker::new(&settings_with_mode(FilterMode::Fuzzy));
    populated.capture(Capture::new("alpha", at(1)));
    populated.set_query("zzz");
    assert_eq!(populated.result_count(), 0);
    assert!(!populated.is_history_empty());
    populated.toggle_mode();
    assert_eq!(populated.result_count(), 0);
    assert!(!populated.is_history_empty());
    populated.set_query("");
    assert!(!populated.is_history_empty());
}

#[test]
fn history_is_empty_again_after_the_last_entry_expires_on_window_open() {
    let mut picker = Picker::new(&settings_with_limits(10, 1_000, 1));
    picker.capture(Capture::new("solo", at(0)));
    picker.open_window(at(DAY.as_secs() - 1));
    assert!(!picker.is_history_empty());

    picker.open_window(at(DAY.as_secs()));

    assert!(picker.is_history_empty());
}

#[test]
fn history_is_empty_again_after_applying_a_tighter_age_window() {
    let mut picker = Picker::new(&settings_with_limits(10, 1_000, 10));
    picker.capture(Capture::new("solo", at(0)));

    picker.apply_settings(&settings_with_limits(10, 1_000, 1), at(DAY.as_secs()));

    assert!(picker.is_history_empty());
}

#[test]
fn ascii_fuzzy_control_character_queries_bold_every_occurrence() {
    for control in ['\0', '\u{1}', '\u{2}', '\u{3}', '\u{1f}', '\u{7f}'] {
        let mut picker = Picker::new(&settings_with_mode(FilterMode::Fuzzy));
        let text = format!("x{control}y{control}z");
        picker.capture(Capture::new(text.as_str(), at(1)));
        let query = control.to_string();
        picker.set_query(&query);

        assert_eq!(result_texts(&picker), [text.as_str()], "{control:?}");
        assert_eq!(
            result_ranges(&picker),
            [[
                MatchRange { start: 1, end: 2 },
                MatchRange { start: 3, end: 4 },
            ]],
            "{control:?}"
        );

        picker.set_query("x");
        assert_eq!(
            result_ranges(&picker),
            [[MatchRange { start: 0, end: 1 }]],
            "reused scratch after {control:?}"
        );
    }
}

#[test]
fn ascii_fuzzy_query_taking_every_control_candidate_uses_the_unicode_positions() {
    let mut picker = Picker::new(&settings_with_mode(FilterMode::Fuzzy));
    let query = "\0\u{1}\u{2}\u{3}\u{1f}\u{7f}";
    let text = format!("x{query}y{query}");
    picker.capture(Capture::new(text.as_str(), at(1)));
    picker.set_query(query);

    assert_eq!(result_texts(&picker), [text.as_str()]);
    assert_eq!(
        result_ranges(&picker),
        [[
            MatchRange { start: 1, end: 7 },
            MatchRange { start: 8, end: 14 },
        ]]
    );
}

#[test]
fn non_ascii_fuzzy_control_character_queries_bold_every_occurrence() {
    for control in [
        '\0',
        '\u{1}',
        '\u{2}',
        '\u{3}',
        '\u{1f}',
        '\u{7f}',
        '\u{10ffff}',
    ] {
        let mut picker = Picker::new(&settings_with_mode(FilterMode::Fuzzy));
        let text = format!("é{control}x{control}");
        picker.capture(Capture::new(text.as_str(), at(1)));
        let query = control.to_string();
        picker.set_query(&query);

        let expected = if control == '\u{10ffff}' {
            [
                MatchRange { start: 2, end: 6 },
                MatchRange { start: 7, end: 11 },
            ]
        } else {
            [
                MatchRange { start: 2, end: 3 },
                MatchRange { start: 4, end: 5 },
            ]
        };
        assert_eq!(result_texts(&picker), [text.as_str()], "{control:?}");
        assert_eq!(result_ranges(&picker), [expected], "{control:?}");
    }
}

#[test]
fn non_ascii_fuzzy_query_taking_every_sentinel_candidate_masks_matched_graphemes() {
    let mut picker = Picker::new(&settings_with_mode(FilterMode::Fuzzy));
    let query = "\0\u{1}\u{2}\u{3}\u{10ffff}";
    let tail = "\u{1}\u{2}\u{3}\u{10ffff}";
    let text = format!("é{query}{tail}");
    picker.capture(Capture::new(text.as_str(), at(1)));
    picker.set_query(query);

    assert_eq!(result_texts(&picker), [text.as_str()]);
    assert_eq!(result_ranges(&picker), [[MatchRange { start: 2, end: 10 }]]);
}

#[test]
fn non_ascii_fuzzy_positions_bold_multiple_occurrences() {
    for (text, query, expected) in [
        (
            "café x café",
            "café",
            &[
                MatchRange { start: 0, end: 5 },
                MatchRange { start: 8, end: 13 },
            ][..],
        ),
        (
            "éaé",
            "é",
            &[
                MatchRange { start: 0, end: 2 },
                MatchRange { start: 3, end: 5 },
            ][..],
        ),
    ] {
        let mut picker = Picker::new(&settings_with_mode(FilterMode::Fuzzy));
        picker.capture(Capture::new(text, at(1)));
        picker.set_query(query);

        assert_eq!(result_texts(&picker), [text], "{text:?}");
        assert_eq!(result_ranges(&picker), [expected], "{text:?}");
    }
}

#[test]
fn ascii_fuzzy_positions_stay_correct_across_entries_and_queries() {
    let mut picker = Picker::new(&settings_with_mode(FilterMode::Fuzzy));
    picker.capture(Capture::new("cat catXXXcat", at(1)));
    picker.capture(Capture::new("dog dog dog", at(2)));

    picker.set_query("cat");
    assert_eq!(result_texts(&picker), ["cat catXXXcat"]);
    assert_eq!(
        result_ranges(&picker),
        [[
            MatchRange { start: 0, end: 3 },
            MatchRange { start: 4, end: 7 },
            MatchRange { start: 10, end: 13 },
        ]]
    );

    picker.set_query("dog");
    assert_eq!(result_texts(&picker), ["dog dog dog"]);
    assert_eq!(
        result_ranges(&picker),
        [[
            MatchRange { start: 0, end: 3 },
            MatchRange { start: 4, end: 7 },
            MatchRange { start: 8, end: 11 },
        ]]
    );

    picker.set_query("cat");
    assert_eq!(
        result_ranges(&picker),
        [[
            MatchRange { start: 0, end: 3 },
            MatchRange { start: 4, end: 7 },
            MatchRange { start: 10, end: 13 },
        ]]
    );
}

#[test]
fn non_ascii_substring_positions_bold_every_non_overlapping_occurrence() {
    for (text, query, expected) in [
        (
            "café café",
            "café",
            &[
                MatchRange { start: 0, end: 5 },
                MatchRange { start: 6, end: 11 },
            ][..],
        ),
        ("x café", "café", &[MatchRange { start: 2, end: 7 }][..]),
        (
            "CAFÉ café",
            "café",
            &[
                MatchRange { start: 0, end: 5 },
                MatchRange { start: 6, end: 11 },
            ][..],
        ),
        ("xababaé", "aba", &[MatchRange { start: 1, end: 4 }][..]),
        (
            "日本語 test",
            "test",
            &[MatchRange { start: 10, end: 14 }][..],
        ),
    ] {
        let mut picker = Picker::new(&settings_with_mode(FilterMode::Substring));
        picker.capture(Capture::new(text, at(1)));
        picker.set_query(query);

        assert_eq!(result_texts(&picker), [text], "{text:?}");
        assert_eq!(result_ranges(&picker), [expected], "{text:?}");
    }
}

#[test]
fn non_ascii_substring_matches_are_capped() {
    let mut picker = Picker::new(&settings_with_mode(FilterMode::Substring));
    picker.capture(Capture::new("é ".repeat(40), at(1)));
    picker.set_query("é");

    let ranges = result_ranges(&picker);
    assert_eq!(ranges.len(), 1);
    assert_eq!(ranges[0].len(), 32);
    assert_eq!(ranges[0][0], MatchRange { start: 0, end: 2 });
    assert_eq!(ranges[0][31], MatchRange { start: 93, end: 95 });
}

#[test]
fn substring_filter_keeps_only_matching_entries_across_ascii_and_non_ascii_text() {
    let mut picker = Picker::new(&settings_with_mode(FilterMode::Substring));
    picker.capture(Capture::new("café", at(1)));
    picker.capture(Capture::new("日本", at(2)));
    picker.capture(Capture::new("plain", at(3)));

    picker.set_query("café");
    assert_eq!(result_texts(&picker), ["café"]);
    assert_eq!(result_ranges(&picker), [[MatchRange { start: 0, end: 5 }]]);

    picker.set_query("CAFÉ");
    assert_eq!(result_texts(&picker), ["café"]);
    assert_eq!(result_ranges(&picker), [[MatchRange { start: 0, end: 5 }]]);

    picker.set_query("日本");
    assert_eq!(result_texts(&picker), ["日本"]);
    assert_eq!(result_ranges(&picker), [[MatchRange { start: 0, end: 6 }]]);

    picker.set_query("é");
    assert_eq!(result_texts(&picker), ["café"]);
    assert_eq!(result_ranges(&picker), [[MatchRange { start: 3, end: 5 }]]);

    picker.set_query("zzz");
    assert!(picker.results().next().is_none());
}

#[test]
fn capture_keeps_texts_with_an_unfolded_carriage_return_distinct() {
    for (head, candidate) in [
        ("a\rb", "a\nb"),
        ("a\nb", "a\rb"),
        ("a\rbc", "a\nc"),
        ("a\nc", "a\rbc"),
        ("a\r", "a\r\n"),
        ("a\r\n", "a\r"),
    ] {
        let mut picker = Picker::new(&Settings::default());
        picker.capture(Capture::new(head, at(1)));
        picker.capture(Capture::new(candidate, at(2)));

        assert_eq!(
            texts(&picker),
            [candidate, head],
            "{head:?} then {candidate:?}"
        );
        assert_eq!(
            recencies(&picker),
            [at(2), at(1)],
            "{head:?} then {candidate:?}"
        );
    }
}

#[test]
fn capture_compares_mixed_kind_captures_by_fingerprint() {
    for (head, candidate) in [
        (
            other_content("same", b"head other"),
            text_content("same", b"candidate text"),
        ),
        (
            text_content("same", b"head text"),
            other_content("same", b"candidate other"),
        ),
    ] {
        let mut picker = Picker::new(&Settings::default());
        let head_kind = head.kind();
        let candidate_kind = candidate.kind();
        picker.capture(Capture::from_content(head, at(1)));
        picker.capture(Capture::from_content(candidate, at(2)));

        assert_eq!(texts(&picker), ["same", "same"]);
        assert_eq!(recencies(&picker), [at(2), at(1)]);
        assert_eq!(
            entries(&picker)
                .into_iter()
                .map(Entry::kind)
                .collect::<Vec<_>>(),
            [candidate_kind, head_kind]
        );
    }
}
