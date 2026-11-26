use std::time::Duration;

use rappel_core::{
    AppAction, Capture, Entry, FilterMode, FocusDirection, History, HistoryLimits, Hotkey, Key,
    KeyCommand, LeftPaneMetadata, Modifiers, Navigation, Promotion, RecencyTime, Selection,
    Settings, SettingsError, SizeBudget, classify,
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
    assert_eq!(settings.hotkey, Hotkey::new("alt+backquote"));
    assert_eq!(settings.validate(), Ok(()));
}

#[test]
fn settings_validation_rejects_each_out_of_range_knob() {
    let settings = Settings {
        hotkey: Hotkey::new(""),
        ..Settings::default()
    };
    assert_eq!(settings.validate(), Err(SettingsError::EmptyHotkey));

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
        window_height: 1001,
        ..Settings::default()
    };
    assert_eq!(settings.validate(), Err(SettingsError::InvalidWindowHeight));
}

#[test]
fn classified_keys_become_actions_ignored_keys_or_filter_edits() {
    let none = Modifiers::default();
    assert_eq!(
        classify(Key::Enter, none),
        KeyCommand::Action(AppAction::Select)
    );
    assert_eq!(
        classify(Key::Escape, none),
        KeyCommand::Action(AppAction::Close)
    );
    assert_eq!(
        classify(Key::Up, none),
        KeyCommand::Action(AppAction::MoveHighlight(Navigation::Previous))
    );
    assert_eq!(
        classify(Key::PageDown, none),
        KeyCommand::Action(AppAction::MoveHighlight(Navigation::PageDown))
    );
    assert_eq!(
        classify(Key::Tab, none),
        KeyCommand::Action(AppAction::CycleFocus(FocusDirection::Forward))
    );

    let ctrl = Modifiers {
        ctrl: true,
        ..Modifiers::default()
    };
    assert_eq!(
        classify(Key::Char('f'), ctrl),
        KeyCommand::Action(AppAction::ToggleFilterMode)
    );
    assert_eq!(
        classify(Key::Char('c'), ctrl),
        KeyCommand::Action(AppAction::CopySelection)
    );
    assert_eq!(classify(Key::Char('w'), ctrl), KeyCommand::Ignored);

    let shift = Modifiers {
        shift: true,
        ..Modifiers::default()
    };
    assert_eq!(
        classify(Key::Tab, shift),
        KeyCommand::Action(AppAction::CycleFocus(FocusDirection::Backward))
    );

    assert_eq!(classify(Key::Char('a'), none), KeyCommand::FilterEdit);
    assert_eq!(classify(Key::Function(4), none), KeyCommand::Ignored);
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
