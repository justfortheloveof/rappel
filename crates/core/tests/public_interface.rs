use std::time::Duration;

use rappel_core::{
    AppAction, Capture, Duplicate, Entry, FilterMode, FocusDirection, History, Hotkey, Key,
    KeyCommand, LeftPaneMetadata, Modifiers, Navigation, Promotion, RecencyTime, Selection,
    Settings, SettingsError, SizeBudget, classify,
};

fn at(seconds: u64) -> RecencyTime {
    RecencyTime::new(Duration::from_secs(seconds))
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
fn entry_byte_len_counts_utf8_bytes_of_text_only() {
    let entry = Entry::new("é😀", at(1));
    assert_eq!(entry.byte_len(), 6);
}

#[test]
fn duplicate_classification_is_byte_exact_and_case_sensitive() {
    let empty = History::new();
    assert_eq!(empty.duplicate_of_head(""), Duplicate::No);

    let mut history = History::new();
    history.capture(Capture::new("alpha", at(1)));
    assert_eq!(history.duplicate_of_head("alpha"), Duplicate::Yes);
    assert_eq!(history.duplicate_of_head("Alpha"), Duplicate::No);
    assert_eq!(history.duplicate_of_head("alpha "), Duplicate::No);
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

    let texts: Vec<&str> = history.entries().iter().map(Entry::text).collect();
    assert_eq!(texts, ["alpha", "gamma", "beta"]);
    assert_eq!(promoted.text, "alpha");
    assert_eq!(promoted.recency, at(9));
    assert_eq!(history.entries()[0].recency(), at(9));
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
