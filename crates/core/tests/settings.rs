use std::error::Error as _;
use std::fs;
use std::io;
use std::path::Path;
use std::time::Duration;

use rappel_core::{
    Capture, ClearFilterField, FilterMode, InterfaceScaleStep, Keybind, KeybindKey,
    KeybindModifiers, Picker, RecencyTime, Settings, SettingsError, SettingsStore,
    SettingsStoreError, SizeBudget,
};
use tempfile::tempdir;

fn store_in(dir: &Path) -> SettingsStore {
    SettingsStore::at(dir.join("settings.toml"))
}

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
fn interface_scale_defaults_to_100() {
    assert_eq!(Settings::default().interface_scale_percent, 100);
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
    store.save(&Settings::default()).expect("save defaults");

    let old_budget = "size_budget_bytes = 10485760";
    let saved = fs::read_to_string(store.path()).expect("read saved file");
    let written: String = saved
        .split_inclusive('\n')
        .map(|line| {
            if line.starts_with("size_budget_bytes = ") {
                format!("{old_budget}\n")
            } else {
                line.to_owned()
            }
        })
        .collect();
    assert!(written.contains(old_budget));
    fs::write(store.path(), written).expect("write the old budget by hand");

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
    let dir = tempdir().expect("temporary directory");
    let store = store_in(dir.path());
    let others = "max_entries = 12\nleft_pane_metadata = true\nwindow_width = 640\n";
    let expected = Settings {
        max_entries: 12,
        left_pane_metadata: true,
        window_width: 640,
        interface_scale_percent: 100,
        ..Settings::default()
    };

    for line in [
        "interface_scale_percent = \"120\"",
        "interface_scale_percent = true",
        "interface_scale_percent = false",
        "interface_scale_percent = 120.0",
        "interface_scale_percent = 120.5",
        "interface_scale_percent = -1",
        "interface_scale_percent = 19",
        "interface_scale_percent = 501",
    ] {
        fs::write(store.path(), format!("{line}\n{others}")).expect("write bad interface scale");
        assert_eq!(store.load(), expected, "{line}");
    }

    fs::write(store.path(), others).expect("write file without interface scale");
    assert_eq!(store.load(), expected, "missing key");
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
    let dir = tempdir().expect("temporary directory");
    let store = store_in(dir.path());

    for (text, expected) in [("true", true), ("false", false)] {
        fs::write(store.path(), format!("white_space_hints = {text}\n"))
            .expect("write hints by hand");
        assert_eq!(store.load().white_space_hints, expected, "decode {text}");

        let settings = Settings {
            white_space_hints: expected,
            ..Settings::default()
        };
        store.save(&settings).expect("save hints");
        let saved = fs::read_to_string(store.path()).expect("read saved file");
        assert!(
            saved.contains(&format!("white_space_hints = {text}")),
            "encode {text}"
        );
        assert_eq!(
            store.load().white_space_hints,
            expected,
            "round trip {text}"
        );
    }
}

#[test]
fn left_pane_metadata_round_trips_both_values() {
    let dir = tempdir().expect("temporary directory");
    let store = store_in(dir.path());

    for (text, visible) in [("true", true), ("false", false)] {
        fs::write(store.path(), format!("left_pane_metadata = {text}\n"))
            .expect("write metadata by hand");
        assert_eq!(store.load().left_pane_metadata, visible, "decode {text}");

        let settings = Settings {
            left_pane_metadata: visible,
            ..Settings::default()
        };
        store.save(&settings).expect("save metadata");
        let saved = fs::read_to_string(store.path()).expect("read saved file");
        assert!(
            saved.contains(&format!("left_pane_metadata = {text}")),
            "encode {text}"
        );
        assert_eq!(
            store.load().left_pane_metadata,
            visible,
            "round trip {text}"
        );
    }
}

#[test]
fn a_missing_or_wrong_type_left_pane_metadata_loads_as_hidden() {
    let dir = tempdir().expect("temporary directory");
    let store = store_in(dir.path());

    fs::write(store.path(), "max_entries = 12\n").expect("write file without metadata");
    assert!(!store.load().left_pane_metadata, "missing key");
    assert_eq!(store.load().max_entries, 12);

    for text in [
        "left_pane_metadata = 1",
        "left_pane_metadata = \"true\"",
        "left_pane_metadata = \"false\"",
        "left_pane_metadata = [true]",
    ] {
        fs::write(store.path(), format!("{text}\n")).expect("write wrong-type metadata");
        assert!(!store.load().left_pane_metadata, "{text}");
    }
}

#[test]
fn right_pane_line_numbers_round_trips_both_values() {
    let dir = tempdir().expect("temporary directory");
    let store = store_in(dir.path());

    for (text, visible) in [("true", true), ("false", false)] {
        fs::write(store.path(), format!("right_pane_line_numbers = {text}\n"))
            .expect("write line numbers by hand");
        assert_eq!(
            store.load().right_pane_line_numbers,
            visible,
            "decode {text}"
        );

        let settings = Settings {
            right_pane_line_numbers: visible,
            ..Settings::default()
        };
        store.save(&settings).expect("save line numbers");
        let saved = fs::read_to_string(store.path()).expect("read saved file");
        assert!(
            saved.contains(&format!("right_pane_line_numbers = {text}")),
            "encode {text}"
        );
        assert_eq!(
            store.load().right_pane_line_numbers,
            visible,
            "round trip {text}"
        );
    }
}

#[test]
fn unreadable_right_pane_line_numbers_fall_back_to_visible() {
    let dir = tempdir().expect("temporary directory");
    let store = store_in(dir.path());
    let others = "max_entries = 12\nleft_pane_metadata = true\nwindow_width = 640\n";
    let expected = Settings {
        max_entries: 12,
        left_pane_metadata: true,
        window_width: 640,
        ..Settings::default()
    };

    for line in [
        "right_pane_line_numbers = \"false\"",
        "right_pane_line_numbers = \"hidden\"",
        "right_pane_line_numbers = 0",
    ] {
        fs::write(store.path(), format!("{line}\n{others}")).expect("write bad line numbers");
        assert_eq!(store.load(), expected, "{line}");
    }

    fs::write(store.path(), others).expect("write file without line numbers");
    assert_eq!(store.load(), expected, "missing key");
}

#[test]
fn right_pane_inventory_round_trips_both_values() {
    let dir = tempdir().expect("temporary directory");
    let store = store_in(dir.path());

    for (text, visible) in [("true", true), ("false", false)] {
        fs::write(store.path(), format!("right_pane_inventory = {text}\n"))
            .expect("write inventory by hand");
        assert_eq!(store.load().right_pane_inventory, visible, "decode {text}");

        let settings = Settings {
            right_pane_inventory: visible,
            ..Settings::default()
        };
        store.save(&settings).expect("save inventory");
        let saved = fs::read_to_string(store.path()).expect("read saved file");
        assert!(
            saved.contains(&format!("right_pane_inventory = {text}")),
            "encode {text}"
        );
        assert_eq!(
            store.load().right_pane_inventory,
            visible,
            "round trip {text}"
        );
    }
}

#[test]
fn unreadable_right_pane_inventory_falls_back_to_hidden() {
    let dir = tempdir().expect("temporary directory");
    let store = store_in(dir.path());
    let others = "max_entries = 12\nleft_pane_metadata = true\nwindow_width = 640\n";
    let expected = Settings {
        max_entries: 12,
        left_pane_metadata: true,
        window_width: 640,
        // The shipped value, pinned independently of `Settings::default()`.
        right_pane_inventory: false,
        ..Settings::default()
    };

    for line in [
        "right_pane_inventory = \"false\"",
        "right_pane_inventory = \"hidden\"",
        "right_pane_inventory = 0",
    ] {
        fs::write(store.path(), format!("{line}\n{others}")).expect("write bad inventory");
        assert_eq!(store.load(), expected, "{line}");
    }

    fs::write(store.path(), others).expect("write file without inventory");
    assert_eq!(store.load(), expected, "missing key");
}

#[test]
fn clear_filter_field_round_trips_both_values() {
    let dir = tempdir().expect("temporary directory");
    let store = store_in(dir.path());

    for (text, choice) in [
        ("always", ClearFilterField::Always),
        ("on_selection", ClearFilterField::OnSelection),
    ] {
        fs::write(store.path(), format!("clear_filter_field = \"{text}\"\n"))
            .expect("write clear filter field by hand");
        assert_eq!(store.load().clear_filter_field, choice, "decode {text}");

        let settings = Settings {
            clear_filter_field: choice,
            ..Settings::default()
        };
        store.save(&settings).expect("save clear filter field");
        let saved = fs::read_to_string(store.path()).expect("read saved file");
        assert!(
            saved.contains(&format!("clear_filter_field = \"{text}\"")),
            "encode {text}"
        );
        assert_eq!(store.load().clear_filter_field, choice, "round trip {text}");
    }
}

#[test]
fn unreadable_clear_filter_field_falls_back_to_always() {
    let dir = tempdir().expect("temporary directory");
    let store = store_in(dir.path());
    let others = "max_entries = 12\nfilter_mode = \"substring\"\nwindow_width = 640\n";
    let expected = Settings {
        max_entries: 12,
        filter_mode: FilterMode::Substring,
        window_width: 640,
        // The shipped value, pinned independently of `Settings::default()`.
        clear_filter_field: ClearFilterField::Always,
        ..Settings::default()
    };

    for line in [
        "clear_filter_field = \"Always\"",
        "clear_filter_field = \"on-selection\"",
        "clear_filter_field = \"sometimes\"",
        "clear_filter_field = \"\"",
        "clear_filter_field = 1",
        "clear_filter_field = true",
    ] {
        fs::write(store.path(), format!("{line}\n{others}")).expect("write bad clear filter field");
        assert_eq!(store.load(), expected, "{line}");
    }

    fs::write(store.path(), others).expect("write file without clear filter field");
    assert_eq!(store.load(), expected, "missing key");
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
    let dir = tempdir().expect("temporary directory");
    let store = store_in(dir.path());
    let others = "max_entries = 12\nleft_pane_metadata = true\nwindow_width = 640\n";
    let expected = Settings {
        max_entries: 12,
        left_pane_metadata: true,
        window_width: 640,
        // The shipped value, pinned independently of `Settings::default()`.
        white_space_hints: true,
        ..Settings::default()
    };

    for line in [
        "white_space_hints = 42",
        "white_space_hints = \"\"",
        "white_space_hints = \"true\"",
        "white_space_hints = \"false\"",
        "white_space_hints = \"visible\"",
        "white_space_hints = \"hidden\"",
        "white_space_hints = \"unknown\"",
        "white_space_hints = [true]",
        "white_space_hints = 0",
    ] {
        fs::write(store.path(), format!("{line}\n{others}")).expect("write bad hints");
        assert_eq!(store.load(), expected, "{line}");

        store.save(&store.load()).expect("save fallback");
        let saved = fs::read_to_string(store.path()).expect("read saved file");
        assert!(
            saved.contains("white_space_hints = true"),
            "canonical save for {line}"
        );
    }

    fs::write(store.path(), others).expect("write file without hints");
    assert_eq!(store.load(), expected, "missing key");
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
                size_budget: SizeBudget::new(0),
                ..valid.clone()
            },
            SettingsError::InvalidSizeBudget,
        ),
        (
            Settings {
                age_window_days: 0,
                ..valid.clone()
            },
            SettingsError::InvalidAgeWindow,
        ),
        (
            Settings {
                left_pane_percent: 101,
                ..valid.clone()
            },
            SettingsError::InvalidLeftPanePercent,
        ),
        (
            Settings {
                window_width: 319,
                ..valid.clone()
            },
            SettingsError::InvalidWindowWidth,
        ),
        (
            Settings {
                window_height: 299,
                ..valid.clone()
            },
            SettingsError::InvalidWindowHeight,
        ),
        (
            Settings {
                interface_scale_percent: 19,
                ..valid.clone()
            },
            SettingsError::InvalidInterfaceScalePercent,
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
fn history_is_never_written_to_the_settings_file() {
    let dir = tempdir().expect("temporary directory");
    let store = store_in(dir.path());
    store.save(&Settings::default()).expect("save settings");

    let mut picker = Picker::new(&Settings::default());
    picker.capture(Capture::new(
        "secret clipboard value",
        RecencyTime::new(Duration::from_secs(1)),
    ));

    let text = fs::read_to_string(store.path()).expect("read saved file");
    assert!(!text.contains("secret clipboard value"));
    assert!(!text.to_lowercase().contains("history"));
    assert_eq!(store.load(), Settings::default());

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
