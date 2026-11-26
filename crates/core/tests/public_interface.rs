use std::time::Duration;

use rappel_core::{
    AppAction, Capture, Entry, FilterMode, FocusDirection, History, Hotkey, Key, KeyCommand,
    LeftPaneMetadata, Modifiers, Navigation, Promotion, RecencyTime, Selection, Settings,
    SettingsError, SizeBudget, classify,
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
