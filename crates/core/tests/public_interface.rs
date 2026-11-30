use std::time::{Duration, Instant};

use rappel_core::{
    AppAction, Capture, Entry, Filter, FilterMode, FocusDirection, History, HistoryLimits, Key,
    KeyCommand, KeyContext, Keybind, Keyboard, LeftPaneMetadata, MatchRange, Modifiers, Navigation,
    Promotion, RecencyTime, Selection, Settings, SettingsError, SizeBudget, WhiteSpaceHints,
};

fn at(seconds: u64) -> RecencyTime {
    RecencyTime::new(Duration::from_secs(seconds))
}

fn texts(history: &History) -> Vec<&str> {
    history.entries().iter().map(Entry::text).collect()
}

fn recencies(history: &History) -> Vec<RecencyTime> {
    history.entries().iter().map(Entry::recency).collect()
}

fn filter_texts(filter: &Filter) -> Vec<&str> {
    filter
        .results()
        .iter()
        .map(|result| result.text())
        .collect()
}

const DAY: Duration = Duration::from_secs(24 * 60 * 60);

fn limits(max_entries: usize, size_budget: u64, age_window: Duration) -> HistoryLimits {
    HistoryLimits {
        max_entries,
        size_budget: SizeBudget::new(size_budget),
        age_window,
    }
}

#[test]
fn capture_builds_a_history_ordered_newest_first() {
    let mut history = History::new();
    history.capture(Capture::new("alpha", at(1)));
    history.capture(Capture::new("beta", at(2)));
    history.capture(Capture::new("alpha", at(3)));

    let entries: Vec<&Entry> = history.entries().iter().collect();
    assert_eq!(entries.len(), 3);
    assert_eq!(entries[0].text(), "alpha");
    assert_eq!(entries[0].recency(), at(3));
    assert_eq!(entries[1].text(), "beta");
    assert_eq!(entries[1].recency(), at(2));
    assert_eq!(entries[2].text(), "alpha");
    assert_eq!(entries[2].recency(), at(1));
}

#[test]
fn capture_ignores_a_zero_byte_text() {
    let mut history = History::new();
    history.capture(Capture::new("", at(1)));
    assert!(history.is_empty());
}

#[test]
fn capture_stores_whitespace_only_text() {
    let mut history = History::new();
    history.capture(Capture::new(" \t\n", at(2)));
    assert_eq!(history.len(), 1);
    assert_eq!(history.entries()[0].text(), " \t\n");
    assert_eq!(history.entries()[0].recency(), at(2));
}

#[test]
fn entry_byte_len_counts_utf8_bytes_of_text_only() {
    let entry = Entry::new("é😀", at(1));
    assert_eq!(entry.byte_len(), 6);
}

#[test]
fn capture_ignores_a_consecutive_duplicate_without_refreshing_recency() {
    let mut history = History::new();
    history.capture(Capture::new("alpha", at(1)));
    history.capture(Capture::new("alpha", at(5)));

    assert_eq!(history.len(), 1);
    assert_eq!(history.entries()[0].text(), "alpha");
    assert_eq!(history.entries()[0].recency(), at(1));
}

#[test]
fn capture_drops_a_line_ending_equivalent_capture_keeping_the_crlf_head() {
    let mut history = History::new();
    history.capture(Capture::new("a\r\nb", at(1)));
    history.capture(Capture::new("a\nb", at(5)));

    assert_eq!(texts(&history), ["a\r\nb"]);
    assert_eq!(recencies(&history), [at(1)]);
    assert_eq!(history.entries()[0].byte_len(), 4);
}

#[test]
fn capture_drops_a_line_ending_equivalent_capture_keeping_the_lf_head() {
    let mut history = History::new();
    history.capture(Capture::new("a\nb", at(1)));
    history.capture(Capture::new("a\r\nb", at(5)));

    assert_eq!(texts(&history), ["a\nb"]);
    assert_eq!(recencies(&history), [at(1)]);
    assert_eq!(history.entries()[0].byte_len(), 3);
}

#[test]
fn capture_still_drops_a_byte_identical_multiline_candidate() {
    let mut history = History::new();
    history.capture(Capture::new("a\r\nb", at(1)));
    history.capture(Capture::new("a\r\nb", at(5)));

    assert_eq!(texts(&history), ["a\r\nb"]);
    assert_eq!(recencies(&history), [at(1)]);
}

#[test]
fn capture_accepts_a_line_ending_equivalent_text_on_a_non_head_entry() {
    let mut history = History::new();
    history.capture(Capture::new("a\r\nb", at(1)));
    history.capture(Capture::new("between", at(2)));
    history.capture(Capture::new("a\nb", at(3)));

    assert_eq!(texts(&history), ["a\nb", "between", "a\r\nb"]);
    assert_eq!(recencies(&history), [at(3), at(2), at(1)]);
    assert_eq!(history.entries()[2].byte_len(), 4);
}

#[test]
fn a_dropped_line_ending_equivalent_capture_does_not_enforce_limits() {
    let mut history = History::with_limits(limits(10, 1_000, DAY));
    history.capture(Capture::new("a\r\nb", at(1)));
    // This time would expire the head if the dropped candidate reached enforce.
    history.capture(Capture::new("a\nb", at(1 + DAY.as_secs())));

    assert_eq!(texts(&history), ["a\r\nb"]);
    assert_eq!(recencies(&history), [at(1)]);
}

#[test]
fn capture_compares_text_byte_for_byte_without_case_folding_normalising_or_trimming() {
    let mut history = History::new();
    history.capture(Capture::new("alpha", at(1)));
    history.capture(Capture::new("alpha ", at(2)));
    history.capture(Capture::new("Alpha", at(3)));
    history.capture(Capture::new("e\u{301}", at(4)));
    history.capture(Capture::new("\u{e9}", at(5)));

    let texts = texts(&history);
    assert_eq!(texts, ["\u{e9}", "e\u{301}", "Alpha", "alpha ", "alpha"]);
}

#[test]
fn selection_promotes_entry_and_refreshes_recency() {
    let mut history = History::new();
    history.capture(Capture::new("alpha", at(1)));
    history.capture(Capture::new("beta", at(2)));
    history.capture(Capture::new("gamma", at(3)));

    let promoted: Promotion = history
        .select(Selection::new(2, at(9)))
        .expect("index within history");

    let texts = texts(&history);
    assert_eq!(texts, ["alpha", "gamma", "beta"]);
    assert_eq!(promoted.text, "alpha");
    assert_eq!(promoted.recency, at(9));
    assert_eq!(history.entries()[0].recency(), at(9));
}

#[test]
fn selection_of_the_newest_entry_refreshes_its_recency() {
    let mut history = History::new();
    history.capture(Capture::new("alpha", at(1)));
    history.capture(Capture::new("beta", at(2)));

    history
        .select(Selection::new(0, at(9)))
        .expect("index within history");

    let texts = texts(&history);
    assert_eq!(texts, ["beta", "alpha"]);
    assert_eq!(history.len(), 2);
    assert_eq!(history.entries()[0].recency(), at(9));
}

#[test]
fn selection_preserves_adjacent_identical_entries() {
    let mut history = History::new();
    history.capture(Capture::new("alpha", at(1)));
    history.capture(Capture::new("beta", at(2)));
    history.capture(Capture::new("alpha", at(3)));

    history
        .select(Selection::new(2, at(9)))
        .expect("index within history");

    let texts = texts(&history);
    assert_eq!(texts, ["alpha", "alpha", "beta"]);
    let recencies = recencies(&history);
    assert_eq!(recencies, [at(9), at(3), at(2)]);
}

#[test]
fn settings_ship_the_shipped_defaults() {
    let settings = Settings::default();
    assert_eq!(settings.max_entries, 1000);
    assert_eq!(settings.size_budget, SizeBudget::new(10_485_760));
    assert_eq!(settings.age_window_days, 30);
    assert_eq!(settings.filter_mode, FilterMode::Fuzzy);
    assert_eq!(settings.left_pane_percent, 34);
    assert_eq!(settings.left_pane_metadata, LeftPaneMetadata::None);
    assert_eq!(settings.window_width, 800);
    assert_eq!(settings.window_height, 600);
    assert_eq!(settings.keybind, Keybind::new("alt+backquote"));
    assert_eq!(settings.white_space_hints, WhiteSpaceHints::all());
    assert_eq!(settings.validate(), Ok(()));
}

#[test]
fn settings_validation_rejects_each_out_of_range_knob() {
    let settings = Settings {
        keybind: Keybind::new(""),
        ..Settings::default()
    };
    assert_eq!(settings.validate(), Err(SettingsError::EmptyKeybind));

    let settings = Settings {
        max_entries: 0,
        ..Settings::default()
    };
    assert_eq!(settings.validate(), Err(SettingsError::InvalidMaxEntries));

    let settings = Settings {
        size_budget: SizeBudget::new(0),
        ..Settings::default()
    };
    assert_eq!(settings.validate(), Err(SettingsError::InvalidSizeBudget));

    let settings = Settings {
        age_window_days: 0,
        ..Settings::default()
    };
    assert_eq!(settings.validate(), Err(SettingsError::InvalidAgeWindow));

    let settings = Settings {
        left_pane_percent: 0,
        ..Settings::default()
    };
    assert_eq!(
        settings.validate(),
        Err(SettingsError::InvalidLeftPanePercent)
    );

    let settings = Settings {
        window_width: 319,
        ..Settings::default()
    };
    assert_eq!(settings.validate(), Err(SettingsError::InvalidWindowWidth));

    let settings = Settings {
        window_height: 299,
        ..Settings::default()
    };
    assert_eq!(settings.validate(), Err(SettingsError::InvalidWindowHeight));
}

#[test]
fn settings_validation_accepts_window_sizes_above_the_old_maximum() {
    let settings = Settings {
        window_width: 2400,
        window_height: 1600,
        ..Settings::default()
    };
    assert_eq!(settings.validate(), Ok(()));
}

#[test]
fn classified_keys_become_actions_ignored_keys_or_filter_edits() {
    let mut keyboard = Keyboard::new();
    let context = KeyContext {
        has_highlight: true,
        selected_bytes: 3,
    };
    let none = Modifiers::default();
    assert_eq!(
        keyboard.handle(Key::Enter, none, context),
        KeyCommand::Action(AppAction::Select)
    );
    assert_eq!(
        keyboard.handle(Key::Escape, none, context),
        KeyCommand::Action(AppAction::Close)
    );
    assert_eq!(
        keyboard.handle(Key::Up, none, context),
        KeyCommand::Action(AppAction::MoveHighlight(Navigation::Previous))
    );
    assert_eq!(
        keyboard.handle(Key::PageDown, none, context),
        KeyCommand::Action(AppAction::MoveHighlight(Navigation::PageDown))
    );

    let ctrl = Modifiers {
        ctrl: true,
        ..Modifiers::default()
    };
    assert_eq!(
        keyboard.handle(Key::Char('f'), ctrl, context),
        KeyCommand::Action(AppAction::ToggleFilterMode)
    );
    assert_eq!(
        keyboard.handle(Key::Char('c'), ctrl, context),
        KeyCommand::Action(AppAction::CopyText)
    );
    assert_eq!(
        keyboard.handle(Key::Char('w'), ctrl, context),
        KeyCommand::Ignored
    );

    keyboard.focus_filter();
    let shift = Modifiers {
        shift: true,
        ..Modifiers::default()
    };
    assert_eq!(
        keyboard.handle(Key::Tab, shift, context),
        KeyCommand::Action(AppAction::CycleFocus(FocusDirection::Backward))
    );
    keyboard.focus_filter();
    assert_eq!(
        keyboard.handle(Key::Tab, none, context),
        KeyCommand::Action(AppAction::CycleFocus(FocusDirection::Forward))
    );

    keyboard.focus_filter();
    assert_eq!(
        keyboard.handle(Key::Char('a'), none, context),
        KeyCommand::FilterEdit
    );
    assert_eq!(
        keyboard.handle(Key::Function(4), none, context),
        KeyCommand::Ignored
    );
}

#[test]
fn history_limits_derive_from_settings_with_age_window_in_days() {
    let settings = Settings {
        max_entries: 7,
        size_budget: SizeBudget::new(64),
        age_window_days: 2,
        ..Settings::default()
    };

    assert_eq!(HistoryLimits::from(&settings), limits(7, 64, 2 * DAY));
}

#[test]
fn capture_evicts_oldest_entries_down_to_configured_count() {
    let mut history = History::with_limits(limits(2, 1_000, DAY));
    history.capture(Capture::new("alpha", at(1)));
    history.capture(Capture::new("beta", at(2)));
    history.capture(Capture::new("gamma", at(3)));

    assert_eq!(texts(&history), ["gamma", "beta"]);
}

#[test]
fn budget_counts_ascii_text_bytes_and_ignores_metadata() {
    let mut history = History::with_limits(limits(10, 9, DAY));
    history.capture(Capture::new("aaa", at(1)));
    history.capture(Capture::new("bbb", at(2)));
    history.capture(Capture::new("ccc", at(3)));
    assert_eq!(texts(&history), ["ccc", "bbb", "aaa"]);

    history.capture(Capture::new("dddd", at(4)));
    assert_eq!(texts(&history), ["dddd", "ccc"]);
}

#[test]
fn budget_counts_one_thousand_ascii_characters_as_one_thousand_bytes() {
    let mut history = History::with_limits(limits(10, 1_000, DAY));
    history.capture(Capture::new("a".repeat(1_000), at(1)));
    assert_eq!(history.len(), 1);

    history.capture(Capture::new("b", at(2)));
    assert_eq!(texts(&history), ["b"]);
}

#[test]
fn budget_counts_an_emoji_as_four_bytes_not_two_utf16_units() {
    let mut history = History::with_limits(limits(10, 3, DAY));
    history.capture(Capture::new("😀", at(1)));
    assert_eq!(history.len(), 1);
    assert_eq!(history.entries()[0].text(), "😀");

    history.capture(Capture::new("x", at(2)));
    assert_eq!(texts(&history), ["x"]);
}

#[test]
fn oversized_capture_is_kept_whole_as_the_only_entry() {
    let mut history = History::with_limits(limits(10, 10, DAY));
    history.capture(Capture::new("small", at(1)));
    history.capture(Capture::new("x".repeat(40), at(2)));
    assert_eq!(history.len(), 1);
    assert_eq!(history.entries()[0].text(), "x".repeat(40));

    history.capture(Capture::new("y".repeat(40), at(3)));
    assert_eq!(history.len(), 1);
    assert_eq!(history.entries()[0].text(), "y".repeat(40));
}

#[test]
fn entry_expires_when_age_reaches_window_and_younger_survives() {
    let mut history = History::with_limits(limits(10, 1_000, DAY));
    history.capture(Capture::new("boundary", at(100)));

    history.open_window(at(100 + DAY.as_secs() - 1));
    assert_eq!(texts(&history), ["boundary"]);

    history.open_window(at(100 + DAY.as_secs()));
    assert!(history.is_empty());
}

#[test]
fn expired_only_entry_leaves_empty_history_on_window_open() {
    let mut history = History::with_limits(limits(10, 1_000, DAY));
    history.capture(Capture::new("solo", at(0)));

    history.open_window(at(DAY.as_secs()));
    assert!(history.is_empty());

    history.capture(Capture::new("fresh", at(DAY.as_secs())));
    assert_eq!(texts(&history), ["fresh"]);
}

#[test]
fn expired_entries_are_dropped_on_next_capture_after_idling() {
    let mut history = History::with_limits(limits(10, 1_000, DAY));
    history.capture(Capture::new("stale", at(0)));
    history.capture(Capture::new("fresh", at(DAY.as_secs())));

    assert_eq!(texts(&history), ["fresh"]);
}

#[test]
fn changed_limits_apply_on_next_window_open_and_next_capture() {
    let mut history = History::with_limits(limits(10, 1_000, DAY));
    history.capture(Capture::new("alpha", at(1)));
    history.capture(Capture::new("beta", at(2)));

    history.set_limits(limits(1, 1_000, DAY));
    assert_eq!(texts(&history), ["beta", "alpha"]);

    history.open_window(at(3));
    assert_eq!(texts(&history), ["beta"]);

    history.set_limits(limits(3, 1_000, DAY));
    history.capture(Capture::new("gamma", at(4)));
    assert_eq!(texts(&history), ["gamma", "beta"]);
}

#[test]
fn eviction_removes_oldest_when_all_limits_are_exceeded() {
    let mut history = History::with_limits(limits(1, 3, DAY));
    history.capture(Capture::new("a", at(0)));
    history.capture(Capture::new("bb", at(1)));
    history.capture(Capture::new("ccc", at(2)));

    assert_eq!(texts(&history), ["ccc"]);

    history.open_window(at(DAY.as_secs() + 2));
    assert!(history.is_empty());
}

#[test]
fn an_expired_oldest_entry_is_dropped_on_capture_even_while_count_and_bytes_fit() {
    let mut history = History::with_limits(limits(3, 4, DAY));
    history.capture(Capture::new("aaaa", at(0)));

    history.capture(Capture::new("b", at(DAY.as_secs())));
    assert_eq!(texts(&history), ["b"]);

    history.capture(Capture::new("c", at(DAY.as_secs() + 1)));
    assert_eq!(texts(&history), ["c", "b"]);
}

#[test]
fn pinned_capture_examples_hold_under_configured_limits() {
    let mut distinct = History::with_limits(limits(10, 1_000, DAY));
    distinct.capture(Capture::new("alpha", at(1)));
    distinct.capture(Capture::new("beta", at(2)));
    distinct.capture(Capture::new("alpha", at(3)));
    assert_eq!(texts(&distinct), ["alpha", "beta", "alpha"]);

    let mut collapsed = History::with_limits(limits(10, 1_000, DAY));
    collapsed.capture(Capture::new("alpha", at(1)));
    collapsed.capture(Capture::new("alpha", at(2)));
    assert_eq!(texts(&collapsed), ["alpha"]);

    collapsed.capture(Capture::new("alpha ", at(3)));
    assert_eq!(texts(&collapsed), ["alpha ", "alpha"]);
}

#[test]
fn fuzzy_filter_keeps_subsequence_matches_and_breaks_score_ties_by_recency() {
    let mut history = History::new();
    history.capture(Capture::new("ab1", at(1)));
    history.capture(Capture::new("ab2", at(2)));
    history.capture(Capture::new("ab3", at(3)));
    history.capture(Capture::new("xyz", at(4)));

    let mut filter = Filter::new(FilterMode::Fuzzy);
    filter.set_history(&history);
    filter.set_query("ab");

    let texts = filter_texts(&filter);
    assert_eq!(texts, ["ab3", "ab2", "ab1"]);
}

#[test]
fn substring_filter_keeps_case_folded_contiguous_matches_in_recency_order() {
    let mut history = History::new();
    history.capture(Capture::new("AbX", at(1)));
    history.capture(Capture::new("zzabzz", at(2)));
    history.capture(Capture::new("AB", at(3)));
    history.capture(Capture::new("axby", at(4)));

    let mut filter = Filter::new(FilterMode::Substring);
    filter.set_history(&history);
    filter.set_query("ab");

    let texts = filter_texts(&filter);
    assert_eq!(texts, ["AB", "zzabzz", "AbX"]);
}

#[test]
fn empty_or_whitespace_query_shows_the_whole_history_in_recency_order() {
    let mut history = History::new();
    history.capture(Capture::new("alpha", at(1)));
    history.capture(Capture::new("beta", at(2)));
    history.capture(Capture::new("gamma", at(3)));

    let mut filter = Filter::new(FilterMode::Fuzzy);
    filter.set_history(&history);
    filter.set_query(" \t ");

    let texts = filter_texts(&filter);
    assert_eq!(texts, ["gamma", "beta", "alpha"]);
    assert!(
        filter
            .results()
            .iter()
            .all(|result| result.ranges().is_empty())
    );
}

#[test]
fn substring_positions_mark_the_contiguous_match() {
    let mut history = History::new();
    history.capture(Capture::new("foo AB bar", at(1)));

    let mut filter = Filter::new(FilterMode::Substring);
    filter.set_history(&history);
    filter.set_query("ab");

    let results = filter.results();
    assert_eq!(results[0].ranges(), &[MatchRange { start: 4, end: 6 }]);
}

#[test]
fn fuzzy_query_is_one_literal_needle_with_significant_spaces() {
    let mut history = History::new();
    history.capture(Capture::new("bar foo", at(1)));
    history.capture(Capture::new("foobar", at(2)));
    history.capture(Capture::new("foo bar", at(3)));

    let mut filter = Filter::new(FilterMode::Fuzzy);
    filter.set_history(&history);
    filter.set_query("foo bar");

    let texts = filter_texts(&filter);
    assert_eq!(texts, ["foo bar"]);
}

#[test]
fn a_non_ascii_query_with_spaces_is_still_one_literal_needle() {
    let mut history = History::new();
    history.capture(Capture::new("au café lait", at(1)));
    history.capture(Capture::new("café au lait", at(2)));

    let mut filter = Filter::new(FilterMode::Fuzzy);
    filter.set_history(&history);
    filter.set_query("café au");

    let texts = filter_texts(&filter);
    assert_eq!(texts, ["café au lait"]);
}

#[test]
fn fuzzy_filter_ranks_by_score_before_recency() {
    let mut history = History::new();
    history.capture(Capture::new("zzab", at(1)));
    history.capture(Capture::new("ab", at(2)));

    let mut filter = Filter::new(FilterMode::Fuzzy);
    filter.set_history(&history);
    filter.set_query("ab");

    let texts = filter_texts(&filter);
    assert_eq!(texts, ["ab", "zzab"]);
}

#[test]
fn both_modes_ignore_case_even_when_the_query_has_capitals() {
    let mut history = History::new();
    history.capture(Capture::new("Foo Bar", at(1)));
    history.capture(Capture::new("foo BAR", at(2)));

    let mut fuzzy = Filter::new(FilterMode::Fuzzy);
    fuzzy.set_history(&history);
    fuzzy.set_query("fOO bAr");
    let fuzzy_texts = filter_texts(&fuzzy);
    assert_eq!(fuzzy_texts, ["foo BAR", "Foo Bar"]);

    let mut substring = Filter::new(FilterMode::Substring);
    substring.set_history(&history);
    substring.set_query("fOO bAr");
    let substring_texts = filter_texts(&substring);
    assert_eq!(substring_texts, ["foo BAR", "Foo Bar"]);
}

#[test]
fn matching_does_not_apply_smart_unicode_normalisation() {
    let mut history = History::new();
    history.capture(Capture::new("e\u{301}", at(1)));
    history.capture(Capture::new("\u{e9}", at(2)));

    let mut filter = Filter::new(FilterMode::Fuzzy);
    filter.set_history(&history);
    filter.set_query("\u{e9}");

    let texts = filter_texts(&filter);
    assert_eq!(texts, ["\u{e9}"]);
}

#[test]
fn match_positions_cover_whole_graphemes_in_crlf_normalised_text() {
    let mut history = History::new();
    history.capture(Capture::new("foo\r\nbar😀baz", at(1)));

    let mut filter = Filter::new(FilterMode::Fuzzy);
    filter.set_history(&history);

    filter.set_query("bar");
    let results = filter.results();
    assert_eq!(results[0].text(), "foo\nbar😀baz");
    assert_eq!(results[0].ranges(), &[MatchRange { start: 4, end: 7 }]);

    filter.set_query("😀");
    let results = filter.results();
    assert_eq!(results[0].ranges(), &[MatchRange { start: 7, end: 11 }]);
}

#[test]
fn a_match_on_a_decomposed_character_bolds_the_whole_grapheme() {
    let mut history = History::new();
    history.capture(Capture::new("e\u{301}clair", at(1)));

    let mut filter = Filter::new(FilterMode::Fuzzy);
    filter.set_history(&history);
    filter.set_query("e");

    let results = filter.results();
    assert_eq!(results[0].ranges(), &[MatchRange { start: 0, end: 3 }]);
}

#[test]
fn fuzzy_positions_map_a_matched_grapheme_to_its_byte_span() {
    // "e\u{301}" is one grapheme covering bytes 0..3, so the fourth grapheme
    // 'a' starts at byte 5. Matching always uses grapheme ordinals; the
    // rendered range is the matched grapheme's byte span.
    let mut history = History::new();
    history.capture(Capture::new("e\u{301}clair", at(1)));

    let mut filter = Filter::new(FilterMode::Fuzzy);
    filter.set_history(&history);
    filter.set_query("a");

    let results = filter.results();
    assert_eq!(results[0].ranges(), &[MatchRange { start: 5, end: 6 }]);
}

#[test]
fn substring_bolds_every_occurrence_and_treats_overlaps_as_one_match() {
    let mut history = History::new();
    history.capture(Capture::new("foo AB bar AB baz", at(1)));
    history.capture(Capture::new("aaa", at(2)));

    let mut filter = Filter::new(FilterMode::Substring);
    filter.set_history(&history);
    filter.set_query("ab");

    let results = filter.results();
    assert_eq!(
        results[0].ranges(),
        &[
            MatchRange { start: 4, end: 6 },
            MatchRange { start: 11, end: 13 },
        ]
    );

    filter.set_query("aa");
    let results = filter.results();
    assert_eq!(results[0].ranges(), &[MatchRange { start: 0, end: 2 }]);
}

#[test]
fn fuzzy_bolds_every_occurrence_of_the_query() {
    let mut history = History::new();
    history.capture(Capture::new("cat catXXXcat", at(1)));

    let mut filter = Filter::new(FilterMode::Fuzzy);
    filter.set_history(&history);
    filter.set_query("cat");

    let results = filter.results();
    assert_eq!(
        results[0].ranges(),
        &[
            MatchRange { start: 0, end: 3 },
            MatchRange { start: 4, end: 7 },
            MatchRange { start: 10, end: 13 },
        ]
    );
}

#[test]
fn both_modes_cap_the_matches_recorded_for_one_entry() {
    let mut history = History::new();
    history.capture(Capture::new("cat ".repeat(40), at(1)));

    let mut fuzzy = Filter::new(FilterMode::Fuzzy);
    fuzzy.set_history(&history);
    fuzzy.set_query("cat");
    assert_eq!(fuzzy.results()[0].ranges().len(), 32);

    let mut substring = Filter::new(FilterMode::Substring);
    substring.set_history(&history);
    substring.set_query("cat");
    assert_eq!(substring.results()[0].ranges().len(), 32);
}

#[test]
fn toggling_mode_preserves_the_query_and_reruns_the_search_from_scratch() {
    let mut history = History::new();
    history.capture(Capture::new("ab", at(1)));
    history.capture(Capture::new("zzab", at(2)));

    let mut filter = Filter::new(FilterMode::Fuzzy);
    filter.set_history(&history);
    filter.set_query("ab");
    let texts = filter_texts(&filter);
    assert_eq!(texts, ["ab", "zzab"]);

    filter.toggle_mode();
    assert_eq!(filter.mode(), FilterMode::Substring);
    assert_eq!(filter.query(), "ab");
    let texts = filter_texts(&filter);
    assert_eq!(texts, ["zzab", "ab"]);

    filter.toggle_mode();
    assert_eq!(filter.mode(), FilterMode::Fuzzy);
    let texts = filter_texts(&filter);
    assert_eq!(texts, ["ab", "zzab"]);
}

#[test]
fn query_edits_and_mode_toggles_reset_the_highlight_and_navigation_clamps() {
    let mut history = History::new();
    history.capture(Capture::new("ab1", at(1)));
    history.capture(Capture::new("ab2", at(2)));

    let mut filter = Filter::new(FilterMode::Fuzzy);
    filter.set_history(&history);
    filter.set_query("ab");
    assert_eq!(filter.highlight(), Some(0));
    assert_eq!(
        filter.highlighted().map(|result| result.text()),
        Some("ab2")
    );

    filter.set_highlight(1);
    assert_eq!(filter.highlight(), Some(1));
    filter.set_highlight(99);
    assert_eq!(filter.highlight(), Some(1));

    filter.set_query("ab");
    assert_eq!(filter.highlight(), Some(0));
    filter.set_highlight(1);
    filter.toggle_mode();
    assert_eq!(filter.highlight(), Some(0));

    filter.set_query("absent");
    assert!(filter.results().is_empty());
    assert_eq!(filter.highlight(), None);
    assert!(filter.highlighted().is_none());
    filter.set_highlight(5);
    assert_eq!(filter.highlight(), None);
}

#[test]
fn a_large_history_filters_within_a_generous_frame_budget() {
    let mut history = History::with_limits(limits(2_000, 1_000_000, DAY));
    for index in 0..1_000 {
        history.capture(Capture::new(
            format!("entry {index:04} alpha beta gamma filler text for the haystack"),
            at(index + 1),
        ));
    }

    let mut filter = Filter::new(FilterMode::Fuzzy);
    filter.set_history(&history);
    let started = Instant::now();
    filter.set_query("alpha gamma");
    let elapsed = started.elapsed();

    assert_eq!(filter.results().len(), 1_000);
    // `match_list` blocks the calling thread, so its cost must stay small
    // enough for a typical history to fit a frame. This budget test runs
    // 1,000 entries — ten times the default cap — with a generous 500 ms
    // ceiling (0.5 ms per entry at the ceiling). The bound is loose because
    // debug builds and CI vary, but it still catches an accidental quadratic
    // or alloc-per-entry regression.
    assert!(
        elapsed < Duration::from_millis(500),
        "matching 1,000 entries took {elapsed:?}"
    );
}

#[test]
fn history_starts_empty_and_is_not_shared_between_instances() {
    let configured = limits(10, 1_000, DAY);
    let first = History::with_limits(configured);
    assert!(first.is_empty());
    assert!(History::new().is_empty());

    let mut used = History::with_limits(configured);
    used.capture(Capture::new("alpha", at(1)));
    assert_eq!(texts(&used), ["alpha"]);
    assert!(History::with_limits(configured).is_empty());
}
