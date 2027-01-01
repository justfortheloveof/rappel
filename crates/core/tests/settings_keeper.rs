use std::fs;

mod common;

use common::store_in;
use rappel_core::{
    ClearFilterField, FilterMode, Keybind, KeybindChange, KeybindKey, KeybindModifiers,
    KeybindRegistration, SettingChange, Settings, SettingsEffects, SettingsError, SettingsKeeper,
    SettingsStore, SettingsStoreError, SizeBudget, WindowSize,
};
use tempfile::tempdir;

fn ctrl_k() -> Keybind {
    Keybind::new(
        KeybindModifiers {
            ctrl: true,
            ..KeybindModifiers::default()
        },
        KeybindKey::KeyK,
    )
}

fn persisted(store: &SettingsStore) -> Settings {
    SettingsKeeper::load(Some(store.clone())).values().clone()
}

fn expect_with_label<T, E: std::fmt::Debug>(label: &str, what: &str, result: Result<T, E>) -> T {
    result.unwrap_or_else(|error| panic!("{label}: {what}: {error:?}"))
}

fn assert_change_applies_live_and_flushes(
    label: &str,
    change: SettingChange,
    expected: Settings,
) -> SettingsEffects {
    let dir = tempdir().expect("temporary directory");
    let store = store_in(dir.path());
    let mut keeper = SettingsKeeper::load(Some(store.clone()));

    let effects = expect_with_label(label, "valid change", keeper.apply(change));
    assert_eq!(keeper.values(), &expected, "{label}");
    assert!(!store.path().exists(), "{label}");

    expect_with_label(label, "flush", keeper.flush());
    assert_eq!(persisted(&store), expected, "{label}");
    effects
}

fn assert_bool_setting_round_trips(
    initial: bool,
    first: SettingChange,
    second: SettingChange,
    read: impl Fn(&Settings) -> bool,
) {
    let label = format!("{first:?}");
    let dir = tempdir().expect("temporary directory");
    let store = store_in(dir.path());
    let mut keeper = SettingsKeeper::load(Some(store.clone()));
    assert_eq!(read(keeper.values()), initial, "{label}");

    expect_with_label(&label, "valid change", keeper.apply(first));
    assert_ne!(read(keeper.values()), initial, "{label}");
    assert!(!store.path().exists(), "{label}");

    expect_with_label(&label, "flush", keeper.flush());
    let saved = expect_with_label(&label, "read saved file", fs::read(store.path()));
    assert_ne!(read(&persisted(&store)), initial, "{label}");

    expect_with_label(&label, "valid change", keeper.apply(second));
    assert_eq!(read(keeper.values()), initial, "{label}");
    assert_eq!(
        expect_with_label(&label, "read unchanged file", fs::read(store.path())),
        saved,
        "{label}"
    );

    expect_with_label(&label, "flush", keeper.flush());
    assert_eq!(read(&persisted(&store)), initial, "{label}");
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
fn boolean_setting_changes_round_trip_and_flush() {
    type Case = (bool, SettingChange, SettingChange, fn(&Settings) -> bool);
    let cases: [Case; 4] = [
        (
            true,
            SettingChange::WhiteSpaceHints(false),
            SettingChange::WhiteSpaceHints(true),
            |settings| settings.white_space_hints,
        ),
        (
            false,
            SettingChange::Metadata(true),
            SettingChange::Metadata(false),
            |settings| settings.left_pane_metadata,
        ),
        (
            true,
            SettingChange::RightPaneLineNumbers(false),
            SettingChange::RightPaneLineNumbers(true),
            |settings| settings.right_pane_line_numbers,
        ),
        (
            false,
            SettingChange::RightPaneInventory(true),
            SettingChange::RightPaneInventory(false),
            |settings| settings.right_pane_inventory,
        ),
    ];

    for (initial, first, second, read) in cases {
        assert_bool_setting_round_trips(initial, first, second, read);
    }
}

#[test]
fn single_setting_changes_apply_live_and_flush() {
    let budget = SizeBudget::new(2 * 1024 * 1024);
    let cases = [
        (
            "clear filter field",
            SettingChange::ClearFilterField(ClearFilterField::OnSelection),
            Settings {
                clear_filter_field: ClearFilterField::OnSelection,
                ..Settings::default()
            },
        ),
        (
            "filter mode",
            SettingChange::FilterMode(FilterMode::Substring),
            Settings {
                filter_mode: FilterMode::Substring,
                ..Settings::default()
            },
        ),
        (
            "left pane percent",
            SettingChange::LeftPanePercent(50),
            Settings {
                left_pane_percent: 50,
                ..Settings::default()
            },
        ),
        (
            "max entries",
            SettingChange::MaxEntries(5),
            Settings {
                max_entries: 5,
                ..Settings::default()
            },
        ),
        (
            "size budget",
            SettingChange::SizeBudget(budget),
            Settings {
                size_budget: budget,
                ..Settings::default()
            },
        ),
        (
            "age window days",
            SettingChange::AgeWindowDays(7),
            Settings {
                age_window_days: 7,
                ..Settings::default()
            },
        ),
        (
            "interface scale",
            SettingChange::InterfaceScalePercent(130),
            Settings {
                interface_scale_percent: 130,
                ..Settings::default()
            },
        ),
    ];

    for (label, change, expected) in cases {
        let scale = match change {
            SettingChange::InterfaceScalePercent(percent) => Some(percent),
            _ => None,
        };
        let effects = assert_change_applies_live_and_flushes(label, change, expected);
        if let Some(percent) = scale {
            assert_eq!(effects.interface_scale_percent, Some(percent), "{label}");
        }
    }
}

#[test]
fn invalid_changes_are_neither_applied_nor_persisted() {
    let dir = tempdir().expect("temporary directory");
    let store = store_in(dir.path());
    store.save(&Settings::default()).expect("save defaults");
    let before = fs::read(store.path()).expect("read saved file");
    let mut keeper = SettingsKeeper::load(Some(store.clone()));

    for (label, change, expected) in [
        (
            "interface scale 19%",
            SettingChange::InterfaceScalePercent(19),
            SettingsError::InvalidInterfaceScalePercent,
        ),
        (
            "interface scale 501%",
            SettingChange::InterfaceScalePercent(501),
            SettingsError::InvalidInterfaceScalePercent,
        ),
        (
            "window width 499",
            SettingChange::WindowSize {
                width: 499,
                height: 600,
            },
            SettingsError::InvalidWindowWidth,
        ),
        (
            "size budget 1_073_741_825",
            SettingChange::SizeBudget(SizeBudget::new(1_073_741_825)),
            SettingsError::InvalidSizeBudget,
        ),
    ] {
        assert_eq!(keeper.apply(change).err(), Some(expected), "{label}");
        assert_eq!(keeper.values(), &Settings::default(), "{label}");
        expect_with_label(label, "flush", keeper.flush());
        assert_eq!(
            fs::read(store.path()).expect("read unchanged file"),
            before,
            "{label}"
        );
    }

    let clean_dir = tempdir().expect("temporary directory");
    let clean_store = store_in(clean_dir.path());
    let mut keeper = SettingsKeeper::load(Some(clean_store.clone()));

    assert_eq!(
        keeper
            .apply(SettingChange::WindowSize {
                width: 499,
                height: 600,
            })
            .unwrap_err(),
        SettingsError::InvalidWindowWidth
    );
    assert_eq!(keeper.values(), &Settings::default());
    keeper.flush().expect("flush");
    assert!(!clean_store.path().exists());

    keeper
        .apply(SettingChange::LeftPanePercent(50))
        .expect("valid change");
    assert_eq!(
        keeper.apply(SettingChange::LeftPanePercent(0)).unwrap_err(),
        SettingsError::InvalidLeftPanePercent
    );
    assert_eq!(keeper.values().left_pane_percent, 50);
    assert_eq!(keeper.restore_left_pane_percent(), 50);
    keeper.flush().expect("flush");
    assert_eq!(clean_store.load().left_pane_percent, 50);
}

#[test]
fn unchanged_changes_do_not_dirty_a_clean_keeper_and_keep_a_dirty_keeper_dirty() {
    let dir = tempdir().expect("temporary directory");
    let store = store_in(dir.path());
    let mut keeper = SettingsKeeper::load(Some(store.clone()));

    for change in [
        SettingChange::Metadata(false),
        SettingChange::RightPaneLineNumbers(true),
        SettingChange::RightPaneInventory(false),
        SettingChange::ClearFilterField(ClearFilterField::Always),
    ] {
        let label = format!("{change:?}");
        expect_with_label(&label, "valid change", keeper.apply(change));
        assert!(!store.path().exists(), "{label}");
    }

    let effects = keeper
        .apply(SettingChange::InterfaceScalePercent(100))
        .expect("valid change");
    assert_eq!(effects.interface_scale_percent, Some(100));
    assert!(!store.path().exists());

    keeper.flush().expect("flush");
    assert!(!store.path().exists());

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
