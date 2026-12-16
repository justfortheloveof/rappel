use rappel_core::{
    AGE_WINDOW_DAYS_RANGE, AppAction, ClearFilterField, FilterMode, FocusDirection,
    INTERFACE_SCALE_PERCENT_RANGE, Key, KeyCommand, KeyContext, Keyboard, LEFT_PANE_PERCENT_RANGE,
    MAX_ENTRIES_RANGE, Modifiers, Navigation, READ_CEILING, SIZE_BUDGET_BYTES_RANGE, Settings,
    SettingsError, SizeBudget, WINDOW_HEIGHT_RANGE, WINDOW_WIDTH_RANGE,
};

#[test]
fn read_ceiling_is_fixed_at_128_mib() {
    assert_eq!(READ_CEILING, 134_217_728);
}

#[test]
fn settings_ship_the_shipped_defaults() {
    let settings = Settings::default();
    assert_eq!(settings.max_entries, 1000);
    assert_eq!(settings.size_budget, SizeBudget::new(268_435_456));
    assert_eq!(settings.age_window_days, 30);
    assert_eq!(settings.filter_mode, FilterMode::Fuzzy);
    assert_eq!(settings.clear_filter_field, ClearFilterField::Always);
    assert_eq!(settings.left_pane_percent, 35);
    assert!(settings.right_pane_line_numbers);
    assert!(!settings.right_pane_inventory);
    assert!(!settings.left_pane_metadata);
    assert_eq!(settings.window_width, 800);
    assert_eq!(settings.window_height, 600);
    assert_eq!(settings.keybind.to_string(), "alt+backquote");
    assert!(settings.white_space_hints);
    assert_eq!(settings.interface_scale_percent, 100);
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
    assert_eq!(INTERFACE_SCALE_PERCENT_RANGE, 20..=500);
}

#[test]
fn settings_validation_rejects_each_out_of_range_knob() {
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

    for percent in [19, 501] {
        let settings = Settings {
            interface_scale_percent: percent,
            ..Settings::default()
        };
        assert_eq!(
            settings.validate(),
            Err(SettingsError::InvalidInterfaceScalePercent),
            "{percent}%"
        );
    }

    let settings = Settings {
        window_width: u32::MAX,
        ..Settings::default()
    };
    assert_eq!(settings.validate(), Ok(()));
}

#[test]
fn interface_scale_accepts_its_range_boundaries() {
    for percent in [20, 500] {
        let settings = Settings {
            interface_scale_percent: percent,
            ..Settings::default()
        };
        assert_eq!(settings.validate(), Ok(()), "{percent}%");
    }
}

#[test]
fn settings_validation_accepts_a_large_window_size() {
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

    let mut gear = Keyboard::new();
    gear.handle(Key::Tab, none, context);
    assert_eq!(
        gear.handle(Key::Modifier, none, context),
        KeyCommand::Ignored
    );
    assert_eq!(rappel_core::Focus::Gear, gear.focus());
}
