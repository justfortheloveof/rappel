//! TOML persistence for settings, with per-knob fallback to shipped defaults.
//!
//! File I/O, path resolution and serialisation live here rather than in an
//! adapter because every caller must load and save settings through the core
//! interface. No other policy reaches outside this module: the stored format
//! is translated to and from plain `Settings` at this boundary.

use std::fmt;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use directories::BaseDirs;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use toml::Table;

use crate::settings::{
    FilterMode, Keybind, LeftPaneMetadata, MAX_LEFT_PANE_PERCENT, MIN_AGE_WINDOW_DAYS,
    MIN_LEFT_PANE_PERCENT, MIN_MAX_ENTRIES, MIN_SIZE_BUDGET_BYTES, MIN_WINDOW_HEIGHT,
    MIN_WINDOW_WIDTH, Settings, SettingsError, SizeBudget, WhiteSpaceHints,
};

const APP_FOLDER: &str = "Rappel";
const FILE_NAME: &str = "settings.toml";

/// One settings file at an explicit or roaming-app-data path.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SettingsStore {
    path: PathBuf,
}

impl SettingsStore {
    pub fn at(path: impl Into<PathBuf>) -> Self {
        Self { path: path.into() }
    }

    /// Resolves the roaming data root through `directories`.
    ///
    /// `ProjectDirs` adds platform-specific subfolders and lowercases the
    /// project folder on Linux, so the roaming root is joined with the
    /// application folder directly for a stable path.
    pub fn default_path() -> Option<Self> {
        let base = BaseDirs::new()?;
        Some(Self::at(base.data_dir().join(APP_FOLDER).join(FILE_NAME)))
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
                .map(Keybind::new)
                .filter(|keybind| !keybind.is_empty())
                .unwrap_or(defaults.keybind),
            left_pane_metadata: decode::<StoredLeftPaneMetadata>(&table, "left_pane_metadata")
                .map(LeftPaneMetadata::from)
                .unwrap_or(defaults.left_pane_metadata),
            left_pane_percent: within(
                decode(&table, "left_pane_percent"),
                MIN_LEFT_PANE_PERCENT,
                MAX_LEFT_PANE_PERCENT,
            )
            .unwrap_or(defaults.left_pane_percent),
            window_width: at_least(decode(&table, "window_width"), MIN_WINDOW_WIDTH)
                .unwrap_or(defaults.window_width),
            window_height: at_least(decode(&table, "window_height"), MIN_WINDOW_HEIGHT)
                .unwrap_or(defaults.window_height),
            max_entries: at_least(decode(&table, "max_entries"), MIN_MAX_ENTRIES)
                .unwrap_or(defaults.max_entries),
            size_budget: SizeBudget::new(
                at_least(decode(&table, "size_budget_bytes"), MIN_SIZE_BUDGET_BYTES)
                    .unwrap_or(defaults.size_budget.bytes()),
            ),
            age_window_days: at_least(decode(&table, "age_window_days"), MIN_AGE_WINDOW_DAYS)
                .unwrap_or(defaults.age_window_days),
            filter_mode: decode::<StoredFilterMode>(&table, "filter_mode")
                .map(FilterMode::from)
                .unwrap_or(defaults.filter_mode),
            white_space_hints: decode::<String>(&table, "white_space_hints")
                .and_then(|text| decode_white_space_hints(&text))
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

fn at_least<T: PartialOrd>(value: Option<T>, min: T) -> Option<T> {
    value.filter(|candidate| candidate >= &min)
}

fn within<T: PartialOrd>(value: Option<T>, min: T, max: T) -> Option<T> {
    value.filter(|candidate| candidate >= &min && candidate <= &max)
}

// Pill order is also the file format's order, so a hand-edited file reads in
// the same order as the settings screen.
const WHITE_SPACE_HINT_FLAGS: [(WhiteSpaceHints, &str); 4] = [
    (WhiteSpaceHints::white_space_only(), "white_space_only"),
    (
        WhiteSpaceHints::leading_white_space(),
        "leading_white_space",
    ),
    (
        WhiteSpaceHints::trailing_white_space(),
        "trailing_white_space",
    ),
    (
        WhiteSpaceHints::consecutive_white_space(),
        "consecutive_white_space",
    ),
];

fn encode_white_space_hints(hints: WhiteSpaceHints) -> String {
    if hints == WhiteSpaceHints::none() {
        return "none".to_owned();
    }
    if hints == WhiteSpaceHints::all() {
        return "all".to_owned();
    }
    WHITE_SPACE_HINT_FLAGS
        .iter()
        .filter(|(flag, _)| hints.contains(*flag))
        .map(|(_, name)| *name)
        .collect::<Vec<_>>()
        .join("+")
}

fn decode_white_space_hints(text: &str) -> Option<WhiteSpaceHints> {
    match text {
        "none" => return Some(WhiteSpaceHints::none()),
        "all" => return Some(WhiteSpaceHints::all()),
        _ => {}
    }
    let mut hints = WhiteSpaceHints::none();
    for name in text.split('+') {
        let (flag, _) = WHITE_SPACE_HINT_FLAGS
            .iter()
            .find(|(_, candidate)| *candidate == name)?;
        hints = hints.union(*flag);
    }
    Some(hints)
}

#[derive(Serialize)]
struct StoredSettings {
    keybind: String,
    left_pane_metadata: StoredLeftPaneMetadata,
    left_pane_percent: u8,
    window_width: u32,
    window_height: u32,
    max_entries: u32,
    size_budget_bytes: u64,
    age_window_days: u32,
    filter_mode: StoredFilterMode,
    white_space_hints: String,
}

impl From<&Settings> for StoredSettings {
    fn from(settings: &Settings) -> Self {
        Self {
            keybind: settings.keybind.as_str().to_owned(),
            left_pane_metadata: settings.left_pane_metadata.into(),
            left_pane_percent: settings.left_pane_percent,
            window_width: settings.window_width,
            window_height: settings.window_height,
            max_entries: settings.max_entries,
            size_budget_bytes: settings.size_budget.bytes(),
            age_window_days: settings.age_window_days,
            filter_mode: settings.filter_mode.into(),
            white_space_hints: encode_white_space_hints(settings.white_space_hints),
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
enum StoredLeftPaneMetadata {
    None,
    Age,
    CharCount,
    Both,
}

impl From<LeftPaneMetadata> for StoredLeftPaneMetadata {
    fn from(metadata: LeftPaneMetadata) -> Self {
        match metadata {
            LeftPaneMetadata::None => Self::None,
            LeftPaneMetadata::Age => Self::Age,
            LeftPaneMetadata::CharCount => Self::CharCount,
            LeftPaneMetadata::Both => Self::Both,
        }
    }
}

impl From<StoredLeftPaneMetadata> for LeftPaneMetadata {
    fn from(metadata: StoredLeftPaneMetadata) -> Self {
        match metadata {
            StoredLeftPaneMetadata::None => Self::None,
            StoredLeftPaneMetadata::Age => Self::Age,
            StoredLeftPaneMetadata::CharCount => Self::CharCount,
            StoredLeftPaneMetadata::Both => Self::Both,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{decode_white_space_hints, encode_white_space_hints};
    use crate::settings::WhiteSpaceHints;

    #[test]
    fn hint_names_round_trip_in_pill_order() {
        let cases = [
            ("none", WhiteSpaceHints::none()),
            ("white_space_only", WhiteSpaceHints::white_space_only()),
            (
                "leading_white_space",
                WhiteSpaceHints::leading_white_space(),
            ),
            (
                "trailing_white_space",
                WhiteSpaceHints::trailing_white_space(),
            ),
            (
                "consecutive_white_space",
                WhiteSpaceHints::consecutive_white_space(),
            ),
            ("all", WhiteSpaceHints::all()),
            (
                "leading_white_space+consecutive_white_space",
                WhiteSpaceHints::leading_white_space()
                    .union(WhiteSpaceHints::consecutive_white_space()),
            ),
        ];

        for (text, hints) in cases {
            assert_eq!(encode_white_space_hints(hints), text, "encode {text}");
            assert_eq!(decode_white_space_hints(text), Some(hints), "decode {text}");
        }

        let every_flag = WhiteSpaceHints::white_space_only()
            .union(WhiteSpaceHints::leading_white_space())
            .union(WhiteSpaceHints::trailing_white_space())
            .union(WhiteSpaceHints::consecutive_white_space());
        assert_eq!(encode_white_space_hints(every_flag), "all");
    }

    #[test]
    fn unreadable_hint_values_are_not_decoded() {
        for text in [
            "",
            "  ",
            "unknown",
            "none+leading_white_space",
            "leading_white_space+",
        ] {
            assert_eq!(decode_white_space_hints(text), None, "decode {text}");
        }
    }
}
