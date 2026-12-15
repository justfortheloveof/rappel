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
fn a_white_space_hints_change_survives_a_store_round_trip() {
    let dir = tempdir().expect("temporary directory");
    let mut keeper = SettingsKeeper::load(Some(store_in(dir.path())));
    assert!(keeper.values().white_space_hints);

    let effects = keeper
        .apply(SettingChange::WhiteSpaceHints(false))
        .expect("valid change");

    assert!(effects.save_error.is_none());
    assert!(!keeper.values().white_space_hints);
    let reloaded = SettingsKeeper::load(Some(store_in(dir.path())));
    assert!(!reloaded.values().white_space_hints);

    let effects = keeper
        .apply(SettingChange::WhiteSpaceHints(true))
        .expect("valid change");

    assert!(effects.save_error.is_none());
    assert!(keeper.values().white_space_hints);
    let reloaded = SettingsKeeper::load(Some(store_in(dir.path())));
    assert!(reloaded.values().white_space_hints);
}

#[test]
fn a_left_pane_metadata_change_survives_a_store_round_trip() {
    let dir = tempdir().expect("temporary directory");
    let mut keeper = SettingsKeeper::load(Some(store_in(dir.path())));

    let effects = keeper
        .apply(SettingChange::Metadata(true))
        .expect("valid change");

    assert!(effects.save_error.is_none());
    assert!(keeper.values().left_pane_metadata);
    let reloaded = SettingsKeeper::load(Some(store_in(dir.path())));
    assert!(reloaded.values().left_pane_metadata);

    let effects = keeper
        .apply(SettingChange::Metadata(false))
        .expect("valid change");

    assert!(effects.save_error.is_none());
    assert!(!keeper.values().left_pane_metadata);
    let reloaded = SettingsKeeper::load(Some(store_in(dir.path())));
    assert!(!reloaded.values().left_pane_metadata);
}

#[test]
fn a_right_pane_line_numbers_change_survives_a_store_round_trip() {
    let dir = tempdir().expect("temporary directory");
    let mut keeper = SettingsKeeper::load(Some(store_in(dir.path())));

    let effects = keeper
        .apply(SettingChange::RightPaneLineNumbers(false))
        .expect("valid change");

    assert!(effects.save_error.is_none());
    assert!(!keeper.values().right_pane_line_numbers);
    let reloaded = SettingsKeeper::load(Some(store_in(dir.path())));
    assert!(!reloaded.values().right_pane_line_numbers);
}

#[test]
fn a_right_pane_inventory_change_survives_a_store_round_trip() {
    let dir = tempdir().expect("temporary directory");
    let mut keeper = SettingsKeeper::load(Some(store_in(dir.path())));
    assert!(!keeper.values().right_pane_inventory);

    let effects = keeper
        .apply(SettingChange::RightPaneInventory(true))
        .expect("valid change");

    assert!(effects.save_error.is_none());
    assert!(keeper.values().right_pane_inventory);
    let reloaded = SettingsKeeper::load(Some(store_in(dir.path())));
    assert!(reloaded.values().right_pane_inventory);

    let effects = keeper
        .apply(SettingChange::RightPaneInventory(false))
        .expect("valid change");

    assert!(effects.save_error.is_none());
    assert!(!keeper.values().right_pane_inventory);
    let reloaded = SettingsKeeper::load(Some(store_in(dir.path())));
    assert!(!reloaded.values().right_pane_inventory);
}

#[test]
fn a_clear_filter_field_change_survives_a_store_round_trip() {
    let dir = tempdir().expect("temporary directory");
    let mut keeper = SettingsKeeper::load(Some(store_in(dir.path())));

    let effects = keeper
        .apply(SettingChange::ClearFilterField(
            ClearFilterField::OnSelection,
        ))
        .expect("valid change");

    assert!(effects.save_error.is_none());
    assert_eq!(
        keeper.values().clear_filter_field,
        ClearFilterField::OnSelection
    );
    let reloaded = SettingsKeeper::load(Some(store_in(dir.path())));
    assert_eq!(
        reloaded.values().clear_filter_field,
        ClearFilterField::OnSelection
    );
}

#[test]
fn an_interface_scale_change_is_applied_and_survives_a_store_round_trip() {
    let dir = tempdir().expect("temporary directory");
    let mut keeper = SettingsKeeper::load(Some(store_in(dir.path())));
    assert_eq!(keeper.values().interface_scale_percent, 100);

    let effects = keeper
        .apply(SettingChange::InterfaceScalePercent(130))
        .expect("valid change");

    assert!(effects.save_error.is_none());
    assert_eq!(effects.interface_scale_percent, Some(130));
    assert_eq!(keeper.values().interface_scale_percent, 130);
    let reloaded = SettingsKeeper::load(Some(store_in(dir.path())));
    assert_eq!(reloaded.values().interface_scale_percent, 130);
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
    assert_eq!(fs::read(store.path()).expect("read unchanged file"), before);

    let outcome = keeper.apply(SettingChange::SizeBudget(SizeBudget::new(1_073_741_825)));

    assert!(matches!(outcome, Err(SettingsError::InvalidSizeBudget)));
    assert_eq!(keeper.values(), &Settings::default());
    assert_eq!(fs::read(store.path()).expect("read unchanged file"), before);
}

#[test]
fn an_unchanged_value_writes_no_file() {
    let dir = tempdir().expect("temporary directory");
    let store = store_in(dir.path());
    let mut keeper = SettingsKeeper::load(Some(store.clone()));

    let effects = keeper
        .apply(SettingChange::Metadata(false))
        .expect("valid change");

    assert!(effects.save_error.is_none());
    assert!(!store.path().exists());

    let effects = keeper
        .apply(SettingChange::RightPaneLineNumbers(true))
        .expect("valid change");

    assert!(effects.save_error.is_none());
    assert!(!store.path().exists());

    let effects = keeper
        .apply(SettingChange::RightPaneInventory(false))
        .expect("valid change");

    assert!(effects.save_error.is_none());
    assert!(!store.path().exists());

    let effects = keeper
        .apply(SettingChange::ClearFilterField(ClearFilterField::Always))
        .expect("valid change");

    assert!(effects.save_error.is_none());
    assert!(!store.path().exists());

    let effects = keeper
        .apply(SettingChange::InterfaceScalePercent(100))
        .expect("valid change");

    assert!(effects.save_error.is_none());
    assert_eq!(effects.interface_scale_percent, Some(100));
    assert!(!store.path().exists());

    keeper
        .apply(SettingChange::Metadata(true))
        .expect("valid change");
    assert!(store.path().exists());
}

#[test]
fn a_form_size_asks_for_a_resize_while_an_observed_resize_is_only_saved() {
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
        (store.load().window_width, store.load().window_height),
        (900, 700)
    );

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
    assert_eq!(
        (store.load().window_width, store.load().window_height),
        (1000, 750)
    );
}

#[test]
fn a_failed_save_returns_the_error_while_the_value_still_applies() {
    let dir = tempdir().expect("temporary directory");
    let blocker = dir.path().join("not-a-directory");
    fs::write(&blocker, "block").expect("write blocking file");
    let mut keeper = SettingsKeeper::load(Some(store_in(&blocker)));

    let effects = keeper
        .apply(SettingChange::MaxEntries(5))
        .expect("valid change");

    assert!(matches!(
        effects.save_error,
        Some(SettingsStoreError::Io(_))
    ));
    assert_eq!(keeper.values().max_entries, 5);
}

#[test]
fn rebinding_saves_the_combo_and_returns_it_for_the_os_adapter() {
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
    assert_eq!(store.load().keybind, ctrl_k());
}

#[test]
fn recapturing_the_same_keybind_rebinds_without_saving() {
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
    assert!(effects.save_error.is_none());
    assert_eq!(store.load(), Settings::default());

    fs::remove_file(store.path()).expect("remove saved file");
    let effects = keeper.restore_defaults();
    assert!(effects.resize.is_some());
    assert!(effects.rebind.is_some());
    assert_eq!(effects.interface_scale_percent, Some(100));
    assert!(store.path().exists());
}
