use rappel_core::{
    AGE_WINDOW_DAYS_RANGE, AppAction, FilterMode, FocusDirection, Key, KeyCommand, KeyContext,
    Keybind, Keyboard, LEFT_PANE_PERCENT_RANGE, LeftPaneMetadata, MAX_ENTRIES_RANGE, Modifiers,
    Navigation, SIZE_BUDGET_BYTES_RANGE, Settings, SettingsError, SizeBudget, WINDOW_HEIGHT_RANGE,
    WINDOW_WIDTH_RANGE, WhiteSpaceHints,
};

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
fn each_numeric_knob_has_one_public_range() {
    assert_eq!(LEFT_PANE_PERCENT_RANGE, 1..=100);
    assert_eq!(WINDOW_WIDTH_RANGE, 500..=u32::MAX);
    assert_eq!(WINDOW_HEIGHT_RANGE, 300..=u32::MAX);
    assert_eq!(MAX_ENTRIES_RANGE, 1..=u32::MAX);
    assert_eq!(SIZE_BUDGET_BYTES_RANGE, 1_048_576..=1_073_741_824);
    assert_eq!(AGE_WINDOW_DAYS_RANGE, 1..=u32::MAX);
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

    for bytes in [0, 1_048_575, 1_073_741_825] {
        let settings = Settings {
            size_budget: SizeBudget::new(bytes),
            ..Settings::default()
        };
        assert_eq!(
            settings.validate(),
            Err(SettingsError::InvalidSizeBudget),
            "{bytes} bytes"
        );
    }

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

    let settings = Settings {
        window_width: u32::MAX,
        ..Settings::default()
    };
    assert_eq!(settings.validate(), Ok(()));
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
        KeyCommand::FilterEdit
    );
    assert_eq!(
        keyboard.handle(Key::Char('w'), ctrl, context),
        KeyCommand::FilterEdit
    );
    assert_eq!(
        keyboard.handle(Key::Char('n'), ctrl, context),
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
