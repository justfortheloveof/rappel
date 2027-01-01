use std::error::Error as _;
use std::fs;
use std::io;
use std::time::Duration;

mod common;

use common::store_in;
use rappel_core::{
    Capture, ClearFilterField, FilterMode, InterfaceScaleStep, Keybind, KeybindKey,
    KeybindModifiers, Picker, RecencyTime, Settings, SettingsError, SettingsStore,
    SettingsStoreError, SizeBudget,
};
use tempfile::tempdir;

fn customized() -> Settings {
    Settings {
        keybind: Keybind::new(
            KeybindModifiers {
                ctrl: true,
                shift: true,
                ..KeybindModifiers::default()
            },
            KeybindKey::KeyK,
        ),
        left_pane_metadata: true,
        left_pane_percent: 55,
        right_pane_line_numbers: false,
        right_pane_inventory: false,
        window_width: 640,
        window_height: 480,
        max_entries: 42,
        size_budget: SizeBudget::new(12_345_678),
        age_window_days: 7,
        filter_mode: FilterMode::Substring,
        clear_filter_field: ClearFilterField::OnSelection,
        white_space_hints: false,
        interface_scale_percent: 130,
    }
}

fn round_trips_both_values<T: Copy + PartialEq + std::fmt::Debug>(
    knob: &str,
    cases: &[(&str, T)],
    read: impl Fn(&Settings) -> T,
    set_knob: impl Fn(T) -> Settings,
) {
    let dir = tempdir().expect("temporary directory");
    let store = store_in(dir.path());

    for &(literal, expected) in cases {
        fs::write(store.path(), format!("{knob} = {literal}\n")).expect("write setting by hand");
        assert_eq!(read(&store.load()), expected, "{knob} decode {literal}");

        store.save(&set_knob(expected)).expect("save setting");
        let saved = fs::read_to_string(store.path()).expect("read saved file");
        assert!(
            saved.contains(&format!("{knob} = {literal}")),
            "{knob} encode {literal}"
        );
        assert_eq!(read(&store.load()), expected, "{knob} round trip {literal}");
    }
}

fn unreadable_values_fall_back_to(
    sibling_lines: &str,
    expected: Settings,
    bad_lines: &[&str],
    canonical_save: Option<&str>,
) {
    let dir = tempdir().expect("temporary directory");
    let store = store_in(dir.path());

    for line in bad_lines {
        fs::write(store.path(), format!("{line}\n{sibling_lines}")).expect("write bad setting");
        assert_eq!(store.load(), expected, "{line}");

        if let Some(canonical) = canonical_save {
            store.save(&store.load()).expect("save fallback");
            let saved = fs::read_to_string(store.path()).expect("read saved file");
            assert!(saved.contains(canonical), "canonical save for {line}");
        }
    }

    fs::write(store.path(), sibling_lines).expect("write file without setting");
    assert_eq!(store.load(), expected, "missing key");
}

#[test]
fn missing_settings_file_loads_shipped_defaults() {
    let dir = tempdir().expect("temporary directory");
    let store = SettingsStore::at(dir.path().join("not-created-yet/settings.toml"));

    assert_eq!(store.load(), Settings::default());
}

#[test]
fn a_fresh_store_loads_the_shipped_left_pane_clear_filter_and_inventory_defaults() {
    let dir = tempdir().expect("temporary directory");
    let store = SettingsStore::at(dir.path().join("not-created-yet/settings.toml"));

    let loaded = store.load();
    // The shipped values, pinned independently of `Settings::default()`.
    assert_eq!(loaded.left_pane_percent, 35);
    assert_eq!(loaded.clear_filter_field, ClearFilterField::Always);
    assert!(!loaded.right_pane_inventory);
    assert_eq!(loaded.interface_scale_percent, 100);
}

#[test]
fn interface_scale_steps_by_ten_clamps_and_resets_to_100() {
    let at = |percent| Settings {
        interface_scale_percent: percent,
        ..Settings::default()
    };

    assert_eq!(
        at(100).next_interface_scale_percent(InterfaceScaleStep::In),
        110
    );
    assert_eq!(
        at(100).next_interface_scale_percent(InterfaceScaleStep::Out),
        90
    );
    assert_eq!(
        at(20).next_interface_scale_percent(InterfaceScaleStep::Out),
        20
    );
    assert_eq!(
        at(500).next_interface_scale_percent(InterfaceScaleStep::In),
        500
    );
    assert_eq!(
        at(130).next_interface_scale_percent(InterfaceScaleStep::Reset),
        100
    );
}

#[test]
fn a_file_without_a_size_budget_gets_the_shipped_default() {
    let dir = tempdir().expect("temporary directory");
    let store = store_in(dir.path());

    fs::write(store.path(), "max_entries = 12\n").expect("write file without a budget");
    let loaded = store.load();
    assert_eq!(loaded.size_budget, SizeBudget::new(268_435_456));
    assert_eq!(loaded.size_budget, Settings::default().size_budget);
}

#[test]
fn a_stored_old_default_budget_is_not_migrated() {
    let dir = tempdir().expect("temporary directory");
    let store = store_in(dir.path());
    fs::write(store.path(), "size_budget_bytes = 10485760\n")
        .expect("write the old budget by hand");

    let loaded = store.load();
    assert_eq!(loaded.size_budget, SizeBudget::new(10_485_760));
    assert_eq!(
        loaded,
        Settings {
            size_budget: SizeBudget::new(10_485_760),
            ..Settings::default()
        }
    );
}

#[test]
fn corrupt_settings_file_loads_shipped_defaults() {
    let dir = tempdir().expect("temporary directory");
    let store = store_in(dir.path());

    fs::write(store.path(), "[[[ this is not toml").expect("write corrupt file");
    assert_eq!(store.load(), Settings::default());

    fs::write(store.path(), "42").expect("write non-table document");
    assert_eq!(store.load(), Settings::default());
}

#[test]
fn out_of_range_knobs_fall_back_while_valid_knobs_survive() {
    let dir = tempdir().expect("temporary directory");
    let store = store_in(dir.path());
    fs::write(
        store.path(),
        r#"
keybind = "ctrl+k"
max_entries = 0
size_budget_bytes = 0
age_window_days = 7
filter_mode = "substring"
left_pane_metadata = true
left_pane_percent = 101
window_width = 640
window_height = 9999
"#,
    )
    .expect("write mixed settings");

    let loaded = store.load();
    let defaults = Settings::default();
    assert_eq!(
        loaded.keybind,
        Keybind::new(
            KeybindModifiers {
                ctrl: true,
                ..KeybindModifiers::default()
            },
            KeybindKey::KeyK
        )
    );
    assert_eq!(loaded.max_entries, defaults.max_entries);
    assert_eq!(loaded.size_budget, defaults.size_budget);
    assert_eq!(loaded.age_window_days, 7);
    assert_eq!(loaded.filter_mode, FilterMode::Substring);
    assert!(loaded.left_pane_metadata);
    assert_eq!(loaded.left_pane_percent, defaults.left_pane_percent);
    assert_eq!(loaded.window_width, 640);
    assert_eq!(loaded.window_height, 9999);

    for stored in [1_048_575, 1_073_741_825] {
        fs::write(store.path(), format!("size_budget_bytes = {stored}\n"))
            .expect("write out-of-range budget");
        assert_eq!(store.load().size_budget, defaults.size_budget, "{stored}");
    }

    fs::write(store.path(), "size_budget_bytes = 1572864\n").expect("write fractional MiB");
    assert_eq!(store.load().size_budget, SizeBudget::new(1_572_864));
}

#[test]
fn wrong_type_and_empty_knobs_fall_back_per_knob() {
    let dir = tempdir().expect("temporary directory");
    let store = store_in(dir.path());
    fs::write(
        store.path(),
        r#"
keybind = ""
max_entries = "many"
size_budget_bytes = -1
age_window_days = 0
filter_mode = "unknown"
left_pane_metadata = 3
left_pane_percent = 0
window_width = 100
window_height = 500
"#,
    )
    .expect("write wrong-type settings");

    let loaded = store.load();
    let defaults = Settings::default();
    assert_eq!(loaded.keybind, defaults.keybind);
    assert_eq!(loaded.max_entries, defaults.max_entries);
    assert_eq!(loaded.size_budget, defaults.size_budget);
    assert_eq!(loaded.age_window_days, defaults.age_window_days);
    assert_eq!(loaded.filter_mode, defaults.filter_mode);
    assert!(!loaded.left_pane_metadata);
    assert_eq!(loaded.left_pane_percent, defaults.left_pane_percent);
    assert_eq!(loaded.window_width, defaults.window_width);
    assert_eq!(loaded.window_height, 500);
}

#[test]
fn unreadable_interface_scale_falls_back_to_100_while_valid_siblings_survive() {
    unreadable_values_fall_back_to(
        "max_entries = 12\nleft_pane_metadata = true\nwindow_width = 640\n",
        Settings {
            max_entries: 12,
            left_pane_metadata: true,
            window_width: 640,
            interface_scale_percent: 100,
            ..Settings::default()
        },
        &[
            "interface_scale_percent = \"120\"",
            "interface_scale_percent = true",
            "interface_scale_percent = false",
            "interface_scale_percent = 120.0",
            "interface_scale_percent = 120.5",
            "interface_scale_percent = -1",
            "interface_scale_percent = 19",
            "interface_scale_percent = 501",
        ],
        None,
    );
}

#[test]
fn an_unreadable_keybind_in_the_file_falls_back_to_the_default() {
    for stored in ["", "  \t ", "ctrl+equals", "menu", "super+k", "alt+ctrl+k"] {
        let dir = tempdir().expect("temporary directory");
        let store = store_in(dir.path());
        fs::write(store.path(), format!("keybind = \"{stored}\"\n"))
            .expect("write keybind setting");
        assert_eq!(store.load(), Settings::default());
    }
}

#[test]
fn save_then_load_round_trips_every_knob() {
    let dir = tempdir().expect("temporary directory");
    let store = SettingsStore::at(dir.path().join("nested/deeper/settings.toml"));
    let settings = customized();

    store.save(&settings).expect("save settings");
    assert_eq!(store.load(), settings);

    let text = fs::read_to_string(store.path()).expect("read saved file");
    assert!(text.contains("ctrl+shift+k"));
    assert!(text.contains("max_entries = 42"));
    assert!(text.contains("size_budget_bytes = 12345678"));
    assert!(text.contains("age_window_days = 7"));
    assert!(text.contains("filter_mode = \"substring\""));
    assert!(text.contains("clear_filter_field = \"on_selection\""));
    assert!(text.contains("left_pane_metadata = true"));
    assert!(text.contains("left_pane_percent = 55"));
    assert!(text.contains("right_pane_line_numbers = false"));
    assert!(text.contains("right_pane_inventory = false"));
    assert!(text.contains("window_width = 640"));
    assert!(text.contains("window_height = 480"));
    assert!(text.contains("white_space_hints = false"));
    assert!(text.contains("interface_scale_percent = 130"));
}

#[test]
fn white_space_hints_round_trips_both_boolean_values() {
    round_trips_both_values(
        "white_space_hints",
        &[("true", true), ("false", false)],
        |settings| settings.white_space_hints,
        |white_space_hints| Settings {
            white_space_hints,
            ..Settings::default()
        },
    );
}

#[test]
fn left_pane_metadata_round_trips_both_values() {
    round_trips_both_values(
        "left_pane_metadata",
        &[("true", true), ("false", false)],
        |settings| settings.left_pane_metadata,
        |left_pane_metadata| Settings {
            left_pane_metadata,
            ..Settings::default()
        },
    );
}

#[test]
fn a_missing_or_wrong_type_left_pane_metadata_loads_as_hidden() {
    unreadable_values_fall_back_to(
        "max_entries = 12\n",
        Settings {
            max_entries: 12,
            left_pane_metadata: false,
            ..Settings::default()
        },
        &[
            "left_pane_metadata = 1",
            "left_pane_metadata = \"true\"",
            "left_pane_metadata = \"false\"",
            "left_pane_metadata = [true]",
        ],
        None,
    );
}

#[test]
fn right_pane_line_numbers_round_trips_both_values() {
    round_trips_both_values(
        "right_pane_line_numbers",
        &[("true", true), ("false", false)],
        |settings| settings.right_pane_line_numbers,
        |right_pane_line_numbers| Settings {
            right_pane_line_numbers,
            ..Settings::default()
        },
    );
}

#[test]
fn unreadable_right_pane_line_numbers_fall_back_to_visible() {
    unreadable_values_fall_back_to(
        "max_entries = 12\nleft_pane_metadata = true\nwindow_width = 640\n",
        Settings {
            max_entries: 12,
            left_pane_metadata: true,
            window_width: 640,
            ..Settings::default()
        },
        &[
            "right_pane_line_numbers = \"false\"",
            "right_pane_line_numbers = \"hidden\"",
            "right_pane_line_numbers = 0",
        ],
        None,
    );
}

#[test]
fn right_pane_inventory_round_trips_both_values() {
    round_trips_both_values(
        "right_pane_inventory",
        &[("true", true), ("false", false)],
        |settings| settings.right_pane_inventory,
        |right_pane_inventory| Settings {
            right_pane_inventory,
            ..Settings::default()
        },
    );
}

#[test]
fn unreadable_right_pane_inventory_falls_back_to_hidden() {
    unreadable_values_fall_back_to(
        "max_entries = 12\nleft_pane_metadata = true\nwindow_width = 640\n",
        Settings {
            max_entries: 12,
            left_pane_metadata: true,
            window_width: 640,
            // The shipped value, pinned independently of `Settings::default()`.
            right_pane_inventory: false,
            ..Settings::default()
        },
        &[
            "right_pane_inventory = \"false\"",
            "right_pane_inventory = \"hidden\"",
            "right_pane_inventory = 0",
        ],
        None,
    );
}

#[test]
fn clear_filter_field_round_trips_both_values() {
    round_trips_both_values(
        "clear_filter_field",
        &[
            ("\"always\"", ClearFilterField::Always),
            ("\"on_selection\"", ClearFilterField::OnSelection),
        ],
        |settings| settings.clear_filter_field,
        |clear_filter_field| Settings {
            clear_filter_field,
            ..Settings::default()
        },
    );
}

#[test]
fn unreadable_clear_filter_field_falls_back_to_always() {
    unreadable_values_fall_back_to(
        "max_entries = 12\nfilter_mode = \"substring\"\nwindow_width = 640\n",
        Settings {
            max_entries: 12,
            filter_mode: FilterMode::Substring,
            window_width: 640,
            // The shipped value, pinned independently of `Settings::default()`.
            clear_filter_field: ClearFilterField::Always,
            ..Settings::default()
        },
        &[
            "clear_filter_field = \"Always\"",
            "clear_filter_field = \"on-selection\"",
            "clear_filter_field = \"sometimes\"",
            "clear_filter_field = \"\"",
            "clear_filter_field = 1",
            "clear_filter_field = true",
        ],
        None,
    );
}

#[test]
fn stored_left_pane_percent_and_clear_filter_field_load_as_stored() {
    let dir = tempdir().expect("temporary directory");
    let store = store_in(dir.path());
    fs::write(
        store.path(),
        "left_pane_percent = 34\nclear_filter_field = \"on_selection\"\n",
    )
    .expect("write the previous defaults by hand");

    let loaded = store.load();
    assert_eq!(loaded.left_pane_percent, 34);
    assert_eq!(loaded.clear_filter_field, ClearFilterField::OnSelection);
    assert_eq!(
        loaded,
        Settings {
            left_pane_percent: 34,
            clear_filter_field: ClearFilterField::OnSelection,
            ..Settings::default()
        }
    );
}

#[test]
fn unreadable_white_space_hints_fall_back_to_true_and_are_saved_canonically() {
    unreadable_values_fall_back_to(
        "max_entries = 12\nleft_pane_metadata = true\nwindow_width = 640\n",
        Settings {
            max_entries: 12,
            left_pane_metadata: true,
            window_width: 640,
            // The shipped value, pinned independently of `Settings::default()`.
            white_space_hints: true,
            ..Settings::default()
        },
        &[
            "white_space_hints = 42",
            "white_space_hints = \"\"",
            "white_space_hints = \"true\"",
            "white_space_hints = \"false\"",
            "white_space_hints = \"visible\"",
            "white_space_hints = \"hidden\"",
            "white_space_hints = \"unknown\"",
            "white_space_hints = [true]",
            "white_space_hints = 0",
        ],
        Some("white_space_hints = true"),
    );
}

#[test]
fn save_rejects_invalid_settings_and_leaves_the_file_untouched() {
    let dir = tempdir().expect("temporary directory");
    let store = store_in(dir.path());
    let valid = customized();
    store.save(&valid).expect("save valid settings");
    let before = fs::read(store.path()).expect("read saved file");

    let invalid = [
        (
            Settings {
                max_entries: 0,
                ..valid.clone()
            },
            SettingsError::InvalidMaxEntries,
        ),
        (
            Settings {
                interface_scale_percent: 501,
                ..valid.clone()
            },
            SettingsError::InvalidInterfaceScalePercent,
        ),
    ];
    for (settings, expected) in invalid {
        assert!(matches!(
            store.save(&settings),
            Err(SettingsStoreError::Invalid(error)) if error == expected
        ));
        assert_eq!(fs::read(store.path()).expect("read unchanged file"), before);
    }
}

#[test]
fn settings_store_errors_display_each_variant_exactly() {
    assert_eq!(
        SettingsStoreError::Invalid(SettingsError::InvalidWindowWidth).to_string(),
        "invalid settings: InvalidWindowWidth"
    );
    assert_eq!(
        SettingsStoreError::Io(io::Error::other("boom")).to_string(),
        "could not write settings: boom"
    );
    assert_eq!(
        SettingsStoreError::Encode.to_string(),
        "could not encode settings"
    );
}

#[test]
fn only_the_io_settings_store_error_exposes_a_source() {
    let io_error = SettingsStoreError::Io(io::Error::other("boom"));
    let source = io_error.source().expect("io error is the source");
    assert_eq!(source.to_string(), "boom");

    let invalid = SettingsStoreError::Invalid(SettingsError::InvalidWindowWidth);
    assert!(invalid.source().is_none());

    assert!(SettingsStoreError::Encode.source().is_none());
}

#[test]
fn unknown_settings_keys_are_ignored() {
    let dir = tempdir().expect("temporary directory");
    let store = store_in(dir.path());

    fs::write(
        store.path(),
        "history = [\"secret clipboard value\"]\nmax_entries = 12\n",
    )
    .expect("write unrelated key");
    assert_eq!(store.load().max_entries, 12);
}

#[test]
fn saved_limit_change_is_visible_on_the_next_window_open() {
    let dir = tempdir().expect("temporary directory");
    let store = store_in(dir.path());
    store.save(&Settings::default()).expect("save defaults");

    let mut picker = Picker::new(&store.load());
    picker.capture(Capture::new(
        "alpha",
        RecencyTime::new(Duration::from_secs(1)),
    ));
    picker.capture(Capture::new(
        "beta",
        RecencyTime::new(Duration::from_secs(2)),
    ));
    assert_eq!(picker.results().count(), 2);

    let tighter = Settings {
        max_entries: 1,
        ..Settings::default()
    };
    store.save(&tighter).expect("save tighter limit");
    let loaded = store.load();
    picker.apply_settings(&loaded, RecencyTime::new(Duration::from_secs(3)));

    let texts: Vec<&str> = picker
        .results()
        .map(|result| result.display_text())
        .collect();
    assert_eq!(texts, ["beta"]);
}

#[test]
fn saved_filter_mode_flips_the_active_filter_and_reruns_the_query() {
    let dir = tempdir().expect("temporary directory");
    let store = store_in(dir.path());
    let settings = Settings {
        filter_mode: FilterMode::Substring,
        ..Settings::default()
    };
    store.save(&settings).expect("save filter mode");

    let loaded = store.load();
    let mut picker = Picker::new(&Settings::default());
    picker.capture(Capture::new("ab", RecencyTime::new(Duration::from_secs(1))));
    picker.capture(Capture::new(
        "zzab",
        RecencyTime::new(Duration::from_secs(2)),
    ));

    picker.set_query("ab");
    let first = picker.results().next().map(|result| result.display_text());
    assert_eq!(first, Some("ab"));

    picker.apply_settings(&loaded, RecencyTime::new(Duration::from_secs(3)));
    assert_eq!(picker.mode(), FilterMode::Substring);
    let first = picker.results().next().map(|result| result.display_text());
    assert_eq!(first, Some("zzab"));
}
