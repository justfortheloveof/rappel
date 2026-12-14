//! TOML persistence for settings, with per-knob fallback to shipped defaults.
//!
//! File I/O and serialisation live here rather than in an adapter because
//! every caller must load and save settings through the core interface. No
//! other policy reaches outside this module: the stored format is translated
//! to and from plain `Settings` at this boundary. Where the file lives is the
//! caller's choice and is passed in explicitly.

use std::fmt;
use std::fs;
use std::io;
use std::ops::RangeInclusive;
use std::path::{Path, PathBuf};
use std::str::FromStr;

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use toml::Table;

use crate::keybind::Keybind;
use crate::settings::{
    AGE_WINDOW_DAYS_RANGE, ClearFilterField, FilterMode, LEFT_PANE_PERCENT_RANGE,
    MAX_ENTRIES_RANGE, SIZE_BUDGET_BYTES_RANGE, Settings, SettingsError, SizeBudget,
    WINDOW_HEIGHT_RANGE, WINDOW_WIDTH_RANGE, WhiteSpaceHints,
};

/// One settings file at an explicit path.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SettingsStore {
    path: PathBuf,
}

impl SettingsStore {
    pub fn at(path: impl Into<PathBuf>) -> Self {
        Self { path: path.into() }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Missing, unreadable and corrupt files all yield shipped defaults.
    pub fn load(&self) -> Settings {
        match fs::read_to_string(&self.path) {
            Ok(text) => Self::parse(&text),
            Err(_) => Settings::default(),
        }
    }

    /// Restores each knob independently; a bad value never displaces a good one.
    pub fn parse(text: &str) -> Settings {
        let Some(table) = toml::from_str::<Table>(text).ok() else {
            return Settings::default();
        };
        let defaults = Settings::default();
        Settings {
            keybind: decode::<String>(&table, "keybind")
                .and_then(|text| Keybind::from_str(&text).ok())
                .unwrap_or(defaults.keybind),
            left_pane_metadata: decode(&table, "left_pane_metadata")
                .unwrap_or(defaults.left_pane_metadata),
            left_pane_percent: within(
                decode(&table, "left_pane_percent"),
                &LEFT_PANE_PERCENT_RANGE,
            )
            .unwrap_or(defaults.left_pane_percent),
            right_pane_line_numbers: decode(&table, "right_pane_line_numbers")
                .unwrap_or(defaults.right_pane_line_numbers),
            right_pane_inventory: decode(&table, "right_pane_inventory")
                .unwrap_or(defaults.right_pane_inventory),
            window_width: within(decode(&table, "window_width"), &WINDOW_WIDTH_RANGE)
                .unwrap_or(defaults.window_width),
            window_height: within(decode(&table, "window_height"), &WINDOW_HEIGHT_RANGE)
                .unwrap_or(defaults.window_height),
            max_entries: within(decode(&table, "max_entries"), &MAX_ENTRIES_RANGE)
                .unwrap_or(defaults.max_entries),
            size_budget: SizeBudget::new(
                within(
                    decode(&table, "size_budget_bytes"),
                    &SIZE_BUDGET_BYTES_RANGE,
                )
                .unwrap_or(defaults.size_budget.bytes()),
            ),
            age_window_days: within(decode(&table, "age_window_days"), &AGE_WINDOW_DAYS_RANGE)
                .unwrap_or(defaults.age_window_days),
            filter_mode: decode::<StoredFilterMode>(&table, "filter_mode")
                .map(FilterMode::from)
                .unwrap_or(defaults.filter_mode),
            clear_filter_field: decode::<StoredClearFilterField>(&table, "clear_filter_field")
                .map(ClearFilterField::from)
                .unwrap_or(defaults.clear_filter_field),
            white_space_hints: decode::<StoredWhiteSpaceHints>(&table, "white_space_hints")
                .map(WhiteSpaceHints::from)
                .unwrap_or(defaults.white_space_hints),
        }
    }

    /// Writes the whole settings file after validating every knob.
    pub fn save(&self, settings: &Settings) -> Result<(), SettingsStoreError> {
        settings.validate().map_err(SettingsStoreError::Invalid)?;
        let text = toml::to_string(&StoredSettings::from(settings))
            .map_err(|_| SettingsStoreError::Encode)?;
        if let Some(parent) = self
            .path
            .parent()
            .filter(|parent| !parent.as_os_str().is_empty())
        {
            fs::create_dir_all(parent).map_err(SettingsStoreError::Io)?;
        }
        fs::write(&self.path, text).map_err(SettingsStoreError::Io)?;
        Ok(())
    }
}

#[derive(Debug)]
pub enum SettingsStoreError {
    Invalid(SettingsError),
    Io(io::Error),
    Encode,
}

impl fmt::Display for SettingsStoreError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Invalid(error) => write!(f, "invalid settings: {error:?}"),
            Self::Io(error) => write!(f, "could not write settings: {error}"),
            Self::Encode => write!(f, "could not encode settings"),
        }
    }
}

impl std::error::Error for SettingsStoreError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io(error) => Some(error),
            _ => None,
        }
    }
}

fn decode<T: DeserializeOwned>(table: &Table, key: &str) -> Option<T> {
    table
        .get(key)
        .cloned()
        .and_then(|value| value.try_into().ok())
}

fn within<T: PartialOrd>(value: Option<T>, range: &RangeInclusive<T>) -> Option<T> {
    value.filter(|candidate| range.contains(candidate))
}

#[derive(Serialize)]
struct StoredSettings {
    keybind: String,
    left_pane_metadata: bool,
    left_pane_percent: u8,
    right_pane_line_numbers: bool,
    right_pane_inventory: bool,
    window_width: u32,
    window_height: u32,
    max_entries: u32,
    size_budget_bytes: u64,
    age_window_days: u32,
    filter_mode: StoredFilterMode,
    clear_filter_field: StoredClearFilterField,
    white_space_hints: StoredWhiteSpaceHints,
}

impl From<&Settings> for StoredSettings {
    fn from(settings: &Settings) -> Self {
        Self {
            keybind: settings.keybind.to_string(),
            left_pane_metadata: settings.left_pane_metadata,
            left_pane_percent: settings.left_pane_percent,
            right_pane_line_numbers: settings.right_pane_line_numbers,
            right_pane_inventory: settings.right_pane_inventory,
            window_width: settings.window_width,
            window_height: settings.window_height,
            max_entries: settings.max_entries,
            size_budget_bytes: settings.size_budget.bytes(),
            age_window_days: settings.age_window_days,
            filter_mode: settings.filter_mode.into(),
            clear_filter_field: settings.clear_filter_field.into(),
            white_space_hints: settings.white_space_hints.into(),
        }
    }
}

#[derive(Clone, Copy, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
enum StoredFilterMode {
    Fuzzy,
    Substring,
}

impl From<FilterMode> for StoredFilterMode {
    fn from(mode: FilterMode) -> Self {
        match mode {
            FilterMode::Fuzzy => Self::Fuzzy,
            FilterMode::Substring => Self::Substring,
        }
    }
}

impl From<StoredFilterMode> for FilterMode {
    fn from(mode: StoredFilterMode) -> Self {
        match mode {
            StoredFilterMode::Fuzzy => Self::Fuzzy,
            StoredFilterMode::Substring => Self::Substring,
        }
    }
}

#[derive(Clone, Copy, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
enum StoredClearFilterField {
    Always,
    OnSelection,
}

impl From<ClearFilterField> for StoredClearFilterField {
    fn from(choice: ClearFilterField) -> Self {
        match choice {
            ClearFilterField::Always => Self::Always,
            ClearFilterField::OnSelection => Self::OnSelection,
        }
    }
}

impl From<StoredClearFilterField> for ClearFilterField {
    fn from(choice: StoredClearFilterField) -> Self {
        match choice {
            StoredClearFilterField::Always => Self::Always,
            StoredClearFilterField::OnSelection => Self::OnSelection,
        }
    }
}

#[derive(Clone, Copy, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
enum StoredWhiteSpaceHints {
    Visible,
    Hidden,
}

impl From<WhiteSpaceHints> for StoredWhiteSpaceHints {
    fn from(hints: WhiteSpaceHints) -> Self {
        match hints {
            WhiteSpaceHints::Visible => Self::Visible,
            WhiteSpaceHints::Hidden => Self::Hidden,
        }
    }
}

impl From<StoredWhiteSpaceHints> for WhiteSpaceHints {
    fn from(hints: StoredWhiteSpaceHints) -> Self {
        match hints {
            StoredWhiteSpaceHints::Visible => Self::Visible,
            StoredWhiteSpaceHints::Hidden => Self::Hidden,
        }
    }
}
