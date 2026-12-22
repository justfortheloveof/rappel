use std::fs;
use std::path::Path;

use rappel_core::{
    ClearFilterField, FilterMode, Keybind, KeybindChange, KeybindKey, KeybindModifiers,
    KeybindRegistration, SettingChange, Settings, SettingsError, SettingsKeeper, SettingsStore,
    SettingsStoreError, SizeBudget, WindowSize,
};
use tempfile::tempdir;

fn store_in(dir: &Path) -> SettingsStore {
    SettingsStore::at(dir.join("settings.toml"))
}

fn ctrl_k() -> Keybind {
    Keybind::new(
        KeybindModifiers {
            ctrl: true,
            ..KeybindModifiers::default()
        },
        KeybindKey::KeyK,
    )
}

#[test]
fn loading_without_a_store_yields_defaults() {
    let keeper = SettingsKeeper::load(None);

    assert_eq!(keeper.values(), &Settings::default());
    assert_eq!(
        keeper.keybind_registration(),
        KeybindRegistration::Registered
    );
}

#[test]
fn a_reported_registration_changes_only_the_registration_state() {
    let mut keeper = SettingsKeeper::load(None);

    keeper.report_registration(KeybindRegistration::Failed);
    assert_eq!(keeper.keybind_registration(), KeybindRegistration::Failed);
    assert_eq!(keeper.values().keybind, Keybind::default());

    keeper.report_registration(KeybindRegistration::Registered);
    assert_eq!(
        keeper.keybind_registration(),
        KeybindRegistration::Registered
    );
}

#[test]
fn a_white_space_hints_change_applies_live_and_flush_saves_it() {
    let dir = tempdir().expect("temporary directory");
    let store = store_in(dir.path());
    let mut keeper = SettingsKeeper::load(Some(store.clone()));
    assert!(keeper.values().white_space_hints);

    keeper
        .apply(SettingChange::WhiteSpaceHints(false))
        .expect("valid change");

    assert!(!keeper.values().white_space_hints);
    assert!(!store.path().exists());

    keeper.flush().expect("flush");
    let saved = fs::read(store.path()).expect("read saved file");
    assert!(
        !SettingsKeeper::load(Some(store.clone()))
            .values()
            .white_space_hints
    );

    keeper
        .apply(SettingChange::WhiteSpaceHints(true))
        .expect("valid change");

    assert!(keeper.values().white_space_hints);
    assert_eq!(fs::read(store.path()).expect("read unchanged file"), saved);

    keeper.flush().expect("flush");
    assert!(SettingsKeeper::load(Some(store)).values().white_space_hints);
}

#[test]
fn a_left_pane_metadata_change_applies_live_and_flush_saves_it() {
    let dir = tempdir().expect("temporary directory");
    let store = store_in(dir.path());
    let mut keeper = SettingsKeeper::load(Some(store.clone()));

    keeper
        .apply(SettingChange::Metadata(true))
        .expect("valid change");

    assert!(keeper.values().left_pane_metadata);
    assert!(!store.path().exists());

    keeper.flush().expect("flush");
    let saved = fs::read(store.path()).expect("read saved file");
    assert!(
        SettingsKeeper::load(Some(store.clone()))
            .values()
            .left_pane_metadata
    );

    keeper
        .apply(SettingChange::Metadata(false))
        .expect("valid change");

    assert!(!keeper.values().left_pane_metadata);
    assert_eq!(fs::read(store.path()).expect("read unchanged file"), saved);

    keeper.flush().expect("flush");
    assert!(
        !SettingsKeeper::load(Some(store))
            .values()
            .left_pane_metadata
    );
}

#[test]
fn a_right_pane_line_numbers_change_applies_live_and_flush_saves_it() {
    let dir = tempdir().expect("temporary directory");
    let store = store_in(dir.path());
    let mut keeper = SettingsKeeper::load(Some(store.clone()));
    assert!(keeper.values().right_pane_line_numbers);

    keeper
        .apply(SettingChange::RightPaneLineNumbers(false))
        .expect("valid change");

    assert!(!keeper.values().right_pane_line_numbers);
    assert!(!store.path().exists());

    keeper.flush().expect("flush");
    let saved = fs::read(store.path()).expect("read saved file");
    assert!(
        !SettingsKeeper::load(Some(store.clone()))
            .values()
            .right_pane_line_numbers
    );

    keeper
        .apply(SettingChange::RightPaneLineNumbers(true))
        .expect("valid change");

    assert!(keeper.values().right_pane_line_numbers);
    assert_eq!(fs::read(store.path()).expect("read unchanged file"), saved);

    keeper.flush().expect("flush");
    assert!(
        SettingsKeeper::load(Some(store))
            .values()
            .right_pane_line_numbers
    );
}

#[test]
fn a_right_pane_inventory_change_applies_live_and_flush_saves_it() {
    let dir = tempdir().expect("temporary directory");
    let store = store_in(dir.path());
    let mut keeper = SettingsKeeper::load(Some(store.clone()));
    assert!(!keeper.values().right_pane_inventory);

    keeper
        .apply(SettingChange::RightPaneInventory(true))
        .expect("valid change");

    assert!(keeper.values().right_pane_inventory);
    assert!(!store.path().exists());

    keeper.flush().expect("flush");
    let saved = fs::read(store.path()).expect("read saved file");
    assert!(
        SettingsKeeper::load(Some(store.clone()))
            .values()
            .right_pane_inventory
    );

    keeper
        .apply(SettingChange::RightPaneInventory(false))
        .expect("valid change");

    assert!(!keeper.values().right_pane_inventory);
    assert_eq!(fs::read(store.path()).expect("read unchanged file"), saved);

    keeper.flush().expect("flush");
    assert!(
        !SettingsKeeper::load(Some(store))
            .values()
            .right_pane_inventory
    );
}

#[test]
fn a_clear_filter_field_change_applies_live_and_flush_saves_it() {
    let dir = tempdir().expect("temporary directory");
    let store = store_in(dir.path());
    let mut keeper = SettingsKeeper::load(Some(store.clone()));

    keeper
        .apply(SettingChange::ClearFilterField(
            ClearFilterField::OnSelection,
        ))
        .expect("valid change");

    assert_eq!(
        keeper.values().clear_filter_field,
        ClearFilterField::OnSelection
    );
    assert!(!store.path().exists());

    keeper.flush().expect("flush");
    assert_eq!(
        SettingsKeeper::load(Some(store))
            .values()
            .clear_filter_field,
        ClearFilterField::OnSelection
    );
}

#[test]
fn a_filter_mode_change_applies_live_and_flush_saves_it() {
    let dir = tempdir().expect("temporary directory");
    let store = store_in(dir.path());
    let mut keeper = SettingsKeeper::load(Some(store.clone()));

    keeper
        .apply(SettingChange::FilterMode(FilterMode::Substring))
        .expect("valid change");

    assert_eq!(keeper.values().filter_mode, FilterMode::Substring);
    assert!(!store.path().exists());

    keeper.flush().expect("flush");
    assert_eq!(
        SettingsKeeper::load(Some(store)).values().filter_mode,
        FilterMode::Substring
    );
}

#[test]
fn a_left_pane_percent_change_applies_live_and_flush_saves_it() {
    let dir = tempdir().expect("temporary directory");
    let store = store_in(dir.path());
    let mut keeper = SettingsKeeper::load(Some(store.clone()));

    keeper
        .apply(SettingChange::LeftPanePercent(50))
        .expect("valid change");

    assert_eq!(keeper.values().left_pane_percent, 50);
    assert_eq!(keeper.restore_left_pane_percent(), 50);
    assert!(!store.path().exists());

    keeper.flush().expect("flush");
    assert_eq!(
        SettingsKeeper::load(Some(store)).values().left_pane_percent,
        50
    );
}

#[test]
fn a_max_entries_change_applies_live_and_flush_saves_it() {
    let dir = tempdir().expect("temporary directory");
    let store = store_in(dir.path());
    let mut keeper = SettingsKeeper::load(Some(store.clone()));

    keeper
        .apply(SettingChange::MaxEntries(5))
        .expect("valid change");

    assert_eq!(keeper.values().max_entries, 5);
    assert!(!store.path().exists());

    keeper.flush().expect("flush");
    assert_eq!(SettingsKeeper::load(Some(store)).values().max_entries, 5);
}

#[test]
fn a_size_budget_change_applies_live_and_flush_saves_it() {
    let dir = tempdir().expect("temporary directory");
    let store = store_in(dir.path());
    let mut keeper = SettingsKeeper::load(Some(store.clone()));
    let budget = SizeBudget::new(2 * 1024 * 1024);

    keeper
        .apply(SettingChange::SizeBudget(budget))
        .expect("valid change");

    assert_eq!(keeper.values().size_budget, budget);
    assert!(!store.path().exists());

    keeper.flush().expect("flush");
    assert_eq!(
        SettingsKeeper::load(Some(store)).values().size_budget,
        budget
    );
}

#[test]
fn an_age_window_days_change_applies_live_and_flush_saves_it() {
    let dir = tempdir().expect("temporary directory");
    let store = store_in(dir.path());
    let mut keeper = SettingsKeeper::load(Some(store.clone()));

    keeper
        .apply(SettingChange::AgeWindowDays(7))
        .expect("valid change");

    assert_eq!(keeper.values().age_window_days, 7);
    assert!(!store.path().exists());

    keeper.flush().expect("flush");
    assert_eq!(
        SettingsKeeper::load(Some(store)).values().age_window_days,
        7
    );
}

#[test]
fn an_interface_scale_change_applies_live_and_flush_saves_it() {
    let dir = tempdir().expect("temporary directory");
    let store = store_in(dir.path());
    let mut keeper = SettingsKeeper::load(Some(store.clone()));
    assert_eq!(keeper.values().interface_scale_percent, 100);

    let effects = keeper
        .apply(SettingChange::InterfaceScalePercent(130))
        .expect("valid change");

    assert_eq!(effects.interface_scale_percent, Some(130));
    assert_eq!(keeper.values().interface_scale_percent, 130);
    assert!(!store.path().exists());

    keeper.flush().expect("flush");
    assert_eq!(
        SettingsKeeper::load(Some(store))
            .values()
            .interface_scale_percent,
        130
    );
}

#[test]
fn an_out_of_range_interface_scale_is_neither_applied_nor_persisted() {
    let dir = tempdir().expect("temporary directory");
    let store = store_in(dir.path());
    store.save(&Settings::default()).expect("save defaults");
    let before = fs::read(store.path()).expect("read saved file");
    let mut keeper = SettingsKeeper::load(Some(store.clone()));

    for percent in [19, 501] {
        let outcome = keeper.apply(SettingChange::InterfaceScalePercent(percent));

        assert!(
            matches!(outcome, Err(SettingsError::InvalidInterfaceScalePercent)),
            "{percent}%"
        );
        assert_eq!(keeper.values(), &Settings::default(), "{percent}%");
        keeper.flush().expect("flush");
        assert_eq!(
            fs::read(store.path()).expect("read unchanged file"),
            before,
            "{percent}%"
        );
    }
}

#[test]
fn an_out_of_range_value_is_neither_applied_nor_persisted() {
    let dir = tempdir().expect("temporary directory");
    let store = store_in(dir.path());
    store.save(&Settings::default()).expect("save defaults");
    let before = fs::read(store.path()).expect("read saved file");
    let mut keeper = SettingsKeeper::load(Some(store.clone()));

    let outcome = keeper.apply(SettingChange::WindowSize {
        width: 499,
        height: 600,
    });

    assert!(matches!(outcome, Err(SettingsError::InvalidWindowWidth)));
    assert_eq!(keeper.values(), &Settings::default());
    keeper.flush().expect("flush");
    assert_eq!(fs::read(store.path()).expect("read unchanged file"), before);

    let outcome = keeper.apply(SettingChange::SizeBudget(SizeBudget::new(1_073_741_825)));

    assert!(matches!(outcome, Err(SettingsError::InvalidSizeBudget)));
    assert_eq!(keeper.values(), &Settings::default());
    keeper.flush().expect("flush");
    assert_eq!(fs::read(store.path()).expect("read unchanged file"), before);
}

#[test]
fn an_invalid_change_changes_neither_values_nor_dirty_state() {
    let dir = tempdir().expect("temporary directory");
    let store = store_in(dir.path());
    let mut keeper = SettingsKeeper::load(Some(store.clone()));

    let outcome = keeper.apply(SettingChange::WindowSize {
        width: 499,
        height: 600,
    });
    assert!(matches!(outcome, Err(SettingsError::InvalidWindowWidth)));
    assert_eq!(keeper.values(), &Settings::default());
    keeper.flush().expect("flush");
    assert!(!store.path().exists());

    keeper
        .apply(SettingChange::LeftPanePercent(50))
        .expect("valid change");
    let outcome = keeper.apply(SettingChange::LeftPanePercent(0));
    assert!(matches!(
        outcome,
        Err(SettingsError::InvalidLeftPanePercent)
    ));
    assert_eq!(keeper.values().left_pane_percent, 50);
    assert_eq!(keeper.restore_left_pane_percent(), 50);
    keeper.flush().expect("flush");
    assert_eq!(store.load().left_pane_percent, 50);
}

#[test]
fn an_unchanged_value_does_not_dirty_a_clean_keeper() {
    let dir = tempdir().expect("temporary directory");
    let store = store_in(dir.path());
    let mut keeper = SettingsKeeper::load(Some(store.clone()));

    keeper
        .apply(SettingChange::Metadata(false))
        .expect("valid change");
    assert!(!store.path().exists());

    keeper
        .apply(SettingChange::RightPaneLineNumbers(true))
        .expect("valid change");
    assert!(!store.path().exists());

    keeper
        .apply(SettingChange::RightPaneInventory(false))
        .expect("valid change");
    assert!(!store.path().exists());

    keeper
        .apply(SettingChange::ClearFilterField(ClearFilterField::Always))
        .expect("valid change");
    assert!(!store.path().exists());

    let effects = keeper
        .apply(SettingChange::InterfaceScalePercent(100))
        .expect("valid change");
    assert_eq!(effects.interface_scale_percent, Some(100));
    assert!(!store.path().exists());

    keeper.flush().expect("flush");
    assert!(!store.path().exists());
}

#[test]
fn an_unchanged_change_keeps_a_dirty_keeper_dirty() {
    let dir = tempdir().expect("temporary directory");
    let store = store_in(dir.path());
    let mut keeper = SettingsKeeper::load(Some(store.clone()));

    keeper
        .apply(SettingChange::Metadata(true))
        .expect("valid change");
    assert!(!store.path().exists());

    keeper
        .apply(SettingChange::Metadata(true))
        .expect("valid change");
    assert!(!store.path().exists());

    keeper.flush().expect("flush");
    assert!(
        SettingsKeeper::load(Some(store))
            .values()
            .left_pane_metadata
    );
}

#[test]
fn a_change_reverted_to_the_persisted_value_still_flushes_once() {
    let dir = tempdir().expect("temporary directory");
    let store = store_in(dir.path());
    store.save(&Settings::default()).expect("save defaults");
    let saved = fs::read(store.path()).expect("read saved file");
    let mut keeper = SettingsKeeper::load(Some(store.clone()));
    fs::remove_file(store.path()).expect("remove saved file");

    keeper
        .apply(SettingChange::Metadata(true))
        .expect("valid change");
    keeper
        .apply(SettingChange::Metadata(false))
        .expect("valid change");

    assert_eq!(keeper.values(), &Settings::default());
    assert!(!store.path().exists());

    keeper.flush().expect("flush");
    assert_eq!(fs::read(store.path()).expect("read flushed file"), saved);
    assert_eq!(
        SettingsKeeper::load(Some(store)).values(),
        &Settings::default()
    );
}

#[test]
fn a_form_size_asks_for_a_resize_while_an_observed_resize_only_records() {
    let dir = tempdir().expect("temporary directory");
    let store = store_in(dir.path());
    let mut keeper = SettingsKeeper::load(Some(store.clone()));

    let effects = keeper
        .apply(SettingChange::WindowSize {
            width: 900,
            height: 700,
        })
        .expect("valid change");
    assert_eq!(
        effects.resize,
        Some(WindowSize {
            width: 900,
            height: 700,
        })
    );
    assert_eq!(
        (keeper.values().window_width, keeper.values().window_height),
        (900, 700)
    );
    assert!(!store.path().exists());

    keeper.flush().expect("flush");
    assert_eq!(
        (store.load().window_width, store.load().window_height),
        (900, 700)
    );
    let saved = fs::read(store.path()).expect("read saved file");

    let effects = keeper
        .apply(SettingChange::WindowResized {
            width: 1000,
            height: 750,
        })
        .expect("valid change");
    assert_eq!(effects.resize, None);
    assert_eq!(
        (keeper.values().window_width, keeper.values().window_height),
        (1000, 750)
    );
    assert_eq!(fs::read(store.path()).expect("read unchanged file"), saved);

    keeper.flush().expect("flush");
    assert_eq!(
        (store.load().window_width, store.load().window_height),
        (1000, 750)
    );
}

#[test]
fn rebinding_applies_live_returns_the_change_and_flush_saves_it() {
    let dir = tempdir().expect("temporary directory");
    let store = store_in(dir.path());
    let mut keeper = SettingsKeeper::load(Some(store.clone()));
    keeper.report_registration(KeybindRegistration::Failed);

    let effects = keeper
        .apply(SettingChange::Keybind(ctrl_k()))
        .expect("valid change");

    assert_eq!(keeper.values().keybind, ctrl_k());
    assert_eq!(keeper.keybind_registration(), KeybindRegistration::Failed);
    assert_eq!(
        effects.rebind,
        Some(KeybindChange {
            previous: Keybind::default(),
            current: ctrl_k(),
        })
    );
    assert!(!store.path().exists());

    keeper.flush().expect("flush");
    assert_eq!(store.load().keybind, ctrl_k());
}

#[test]
fn recapturing_the_same_keybind_rebinds_without_dirtying() {
    let dir = tempdir().expect("temporary directory");
    let store = store_in(dir.path());
    let mut keeper = SettingsKeeper::load(Some(store.clone()));

    let effects = keeper
        .apply(SettingChange::Keybind(Keybind::default()))
        .expect("valid change");

    assert_eq!(
        effects.rebind,
        Some(KeybindChange {
            previous: Keybind::default(),
            current: Keybind::default(),
        })
    );
    assert!(!store.path().exists());

    keeper.flush().expect("flush");
    assert!(!store.path().exists());
}

#[test]
fn a_failed_flush_keeps_settings_dirty_and_a_later_flush_retries() {
    let dir = tempdir().expect("temporary directory");
    let blocker = dir.path().join("not-a-directory");
    fs::write(&blocker, "block").expect("write blocking file");
    let store = store_in(&blocker);
    let mut keeper = SettingsKeeper::load(Some(store.clone()));

    keeper
        .apply(SettingChange::MaxEntries(5))
        .expect("valid change");

    assert_eq!(keeper.values().max_entries, 5);
    assert!(matches!(keeper.flush(), Err(SettingsStoreError::Io(_))));
    assert_eq!(keeper.values().max_entries, 5);

    fs::remove_file(&blocker).expect("remove blocking file");
    keeper.flush().expect("retry flush");
    assert_eq!(store.load().max_entries, 5);
}

#[test]
fn a_failed_restore_defaults_flush_retries() {
    let dir = tempdir().expect("temporary directory");
    let blocker = dir.path().join("not-a-directory");
    fs::write(&blocker, "block").expect("write blocking file");
    let store = store_in(&blocker);
    let customized = Settings {
        max_entries: 7,
        ..Settings::default()
    };
    let mut keeper = SettingsKeeper::new(customized, Some(store.clone()));

    keeper.restore_defaults();
    assert_eq!(keeper.values(), &Settings::default());
    assert!(matches!(keeper.flush(), Err(SettingsStoreError::Io(_))));

    fs::remove_file(&blocker).expect("remove blocking file");
    keeper.flush().expect("retry flush");
    assert_eq!(store.load(), Settings::default());
}

#[test]
fn two_flushes_after_a_change_write_once() {
    let dir = tempdir().expect("temporary directory");
    let store = store_in(dir.path());
    let mut keeper = SettingsKeeper::load(Some(store.clone()));

    keeper
        .apply(SettingChange::Metadata(true))
        .expect("valid change");
    keeper.flush().expect("first flush");
    assert!(store.path().exists());

    fs::remove_file(store.path()).expect("remove saved file");
    keeper.flush().expect("second flush");
    assert!(!store.path().exists());
}

#[test]
fn a_clean_flush_leaves_the_file_untouched() {
    let dir = tempdir().expect("temporary directory");
    let store = store_in(dir.path());
    let mut keeper = SettingsKeeper::load(Some(store.clone()));

    keeper.flush().expect("flush without saved file");
    assert!(!store.path().exists());

    store.save(&Settings::default()).expect("save defaults");
    let before = fs::read(store.path()).expect("read saved file");
    keeper.flush().expect("flush with saved file");
    assert_eq!(fs::read(store.path()).expect("read unchanged file"), before);
}

#[test]
fn flush_without_a_store_is_ok() {
    let mut keeper = SettingsKeeper::load(None);

    keeper
        .apply(SettingChange::Metadata(true))
        .expect("valid change");
    keeper.flush().expect("flush without store");
    assert!(keeper.values().left_pane_metadata);

    keeper.restore_defaults();
    keeper.flush().expect("flush after restore without store");
    assert_eq!(keeper.values(), &Settings::default());
}

#[test]
fn a_left_pane_percent_below_100_is_remembered_for_restoring_the_right_pane() {
    let mut keeper = SettingsKeeper::load(None);

    keeper
        .apply(SettingChange::LeftPanePercent(50))
        .expect("valid change");

    assert_eq!(keeper.restore_left_pane_percent(), 50);
}

#[test]
fn hiding_the_right_pane_keeps_the_remembered_percent() {
    let mut keeper = SettingsKeeper::load(None);
    keeper
        .apply(SettingChange::LeftPanePercent(50))
        .expect("valid change");

    keeper
        .apply(SettingChange::LeftPanePercent(100))
        .expect("valid change");

    assert_eq!(keeper.values().left_pane_percent, 100);
    assert_eq!(keeper.restore_left_pane_percent(), 50);
}

#[test]
fn a_stored_hidden_right_pane_restores_to_the_default_percent() {
    let hidden = Settings {
        left_pane_percent: 100,
        ..Settings::default()
    };
    assert_eq!(
        SettingsKeeper::new(hidden, None).restore_left_pane_percent(),
        35
    );

    let half = Settings {
        left_pane_percent: 50,
        ..Settings::default()
    };
    assert_eq!(
        SettingsKeeper::new(half, None).restore_left_pane_percent(),
        50
    );
}

#[test]
fn restore_defaults_resets_the_remembered_percent() {
    let half = Settings {
        left_pane_percent: 50,
        ..Settings::default()
    };
    let mut keeper = SettingsKeeper::new(half, None);
    keeper
        .apply(SettingChange::LeftPanePercent(100))
        .expect("valid change");

    keeper.restore_defaults();

    assert_eq!(keeper.restore_left_pane_percent(), 35);
}

#[test]
fn restore_defaults_resets_every_knob_and_derived_state() {
    let dir = tempdir().expect("temporary directory");
    let store = store_in(dir.path());
    let customized = Settings {
        max_entries: 7,
        left_pane_percent: 90,
        window_width: 1000,
        filter_mode: FilterMode::Substring,
        clear_filter_field: ClearFilterField::OnSelection,
        keybind: ctrl_k(),
        white_space_hints: false,
        left_pane_metadata: true,
        right_pane_line_numbers: false,
        right_pane_inventory: false,
        interface_scale_percent: 150,
        ..Settings::default()
    };
    let mut keeper = SettingsKeeper::new(customized, Some(store.clone()));
    keeper.report_registration(KeybindRegistration::Failed);

    let effects = keeper.restore_defaults();

    assert_eq!(keeper.values(), &Settings::default());
    assert_eq!(keeper.keybind_registration(), KeybindRegistration::Failed);
    assert_eq!(
        effects.resize,
        Some(WindowSize {
            width: 800,
            height: 600,
        })
    );
    assert_eq!(
        effects.rebind,
        Some(KeybindChange {
            previous: ctrl_k(),
            current: Keybind::default(),
        })
    );
    assert_eq!(effects.interface_scale_percent, Some(100));
    assert!(!store.path().exists());

    keeper.flush().expect("flush");
    assert_eq!(
        SettingsKeeper::load(Some(store)).values(),
        &Settings::default()
    );
}

#[test]
fn restore_defaults_applies_live_and_marks_dirty_only_when_values_change() {
    let dir = tempdir().expect("temporary directory");
    let store = store_in(dir.path());
    let customized = Settings {
        max_entries: 7,
        left_pane_percent: 90,
        window_width: 1000,
        keybind: ctrl_k(),
        ..Settings::default()
    };
    let mut keeper = SettingsKeeper::new(customized, Some(store.clone()));

    let effects = keeper.restore_defaults();

    assert_eq!(keeper.values(), &Settings::default());
    assert_eq!(
        effects.resize,
        Some(WindowSize {
            width: 800,
            height: 600,
        })
    );
    assert_eq!(
        effects.rebind,
        Some(KeybindChange {
            previous: ctrl_k(),
            current: Keybind::default(),
        })
    );
    assert_eq!(effects.interface_scale_percent, Some(100));
    assert!(!store.path().exists());

    keeper.flush().expect("flush");
    assert_eq!(
        SettingsKeeper::load(Some(store.clone())).values(),
        &Settings::default()
    );

    fs::remove_file(store.path()).expect("remove saved file");
    let effects = keeper.restore_defaults();
    assert_eq!(
        effects.resize,
        Some(WindowSize {
            width: 800,
            height: 600,
        })
    );
    assert!(effects.rebind.is_some());
    assert_eq!(effects.interface_scale_percent, Some(100));

    keeper.flush().expect("flush after unchanged restore");
    assert!(!store.path().exists());
}
