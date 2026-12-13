//! Settings values, shipped defaults and range validation.

use std::ops::RangeInclusive;

use crate::keybind::Keybind;

pub const LEFT_PANE_PERCENT_RANGE: RangeInclusive<u8> = 1..=100;
/// The left-pane percent that leaves no room for the right pane at any width.
pub const HIDDEN_PERCENT: u8 = *LEFT_PANE_PERCENT_RANGE.end();
pub const WINDOW_WIDTH_RANGE: RangeInclusive<u32> = 500..=u32::MAX;
pub const WINDOW_HEIGHT_RANGE: RangeInclusive<u32> = 300..=u32::MAX;
pub const MAX_ENTRIES_RANGE: RangeInclusive<u32> = 1..=u32::MAX;
/// 1 MiB to 1 GiB.
pub const SIZE_BUDGET_BYTES_RANGE: RangeInclusive<u64> = 1_048_576..=1_073_741_824;
pub const AGE_WINDOW_DAYS_RANGE: RangeInclusive<u32> = 1..=u32::MAX;

/// The total bytes held by the entries, not a per-entry cap.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd)]
pub struct SizeBudget(u64);

impl SizeBudget {
    /// 256 MiB.
    pub const DEFAULT_BYTES: u64 = 256 * 1024 * 1024;

    pub const fn new(bytes: u64) -> Self {
        Self(bytes)
    }

    pub const fn bytes(self) -> u64 {
        self.0
    }
}

impl Default for SizeBudget {
    fn default() -> Self {
        Self(Self::DEFAULT_BYTES)
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum FilterMode {
    Fuzzy,
    Substring,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ClearFilterField {
    Always,
    OnSelection,
}

/// The entry metadata shown in the History pane: a set of flags, so any mix of
/// its values can be selected at once.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct LeftPaneMetadata(u8);

impl LeftPaneMetadata {
    const AGE: u8 = 1 << 0;
    const CHAR_COUNT: u8 = 1 << 1;
    const LINE_COUNT: u8 = 1 << 2;
    const ALL_FLAGS: u8 = Self::AGE | Self::CHAR_COUNT | Self::LINE_COUNT;

    pub const fn none() -> Self {
        Self(0)
    }

    pub const fn all() -> Self {
        Self(Self::ALL_FLAGS)
    }

    pub const fn age() -> Self {
        Self(Self::AGE)
    }

    pub const fn char_count() -> Self {
        Self(Self::CHAR_COUNT)
    }

    pub const fn line_count() -> Self {
        Self(Self::LINE_COUNT)
    }

    pub const fn union(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }

    pub const fn without(self, other: Self) -> Self {
        Self(self.0 & !other.0)
    }

    /// True when every flag in `other` is present.
    pub const fn contains(self, other: Self) -> bool {
        self.0 & other.0 == other.0
    }
}

impl Default for LeftPaneMetadata {
    fn default() -> Self {
        Self::none()
    }
}

/// Whether white-space hints are shown in a rendered Entry.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum WhiteSpaceHints {
    #[default]
    Visible,
    Hidden,
}

/// A window's inner size in whole pixels.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct WindowSize {
    pub width: u32,
    pub height: u32,
}

/// The complete set of user knobs, independent of any storage format.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Settings {
    pub keybind: Keybind,
    pub left_pane_metadata: LeftPaneMetadata,
    pub left_pane_percent: u8,
    pub right_pane_line_numbers: bool,
    pub window_width: u32,
    pub window_height: u32,
    pub max_entries: u32,
    pub size_budget: SizeBudget,
    pub age_window_days: u32,
    pub filter_mode: FilterMode,
    pub clear_filter_field: ClearFilterField,
    pub white_space_hints: WhiteSpaceHints,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            keybind: Keybind::default(),
            left_pane_metadata: LeftPaneMetadata::none(),
            left_pane_percent: 34,
            right_pane_line_numbers: true,
            window_width: 800,
            window_height: 600,
            max_entries: 1000,
            size_budget: SizeBudget::default(),
            age_window_days: 30,
            filter_mode: FilterMode::Fuzzy,
            clear_filter_field: ClearFilterField::OnSelection,
            white_space_hints: WhiteSpaceHints::Visible,
        }
    }
}

impl Settings {
    pub fn validate(&self) -> Result<(), SettingsError> {
        if !MAX_ENTRIES_RANGE.contains(&self.max_entries) {
            return Err(SettingsError::InvalidMaxEntries);
        }
        if !SIZE_BUDGET_BYTES_RANGE.contains(&self.size_budget.bytes()) {
            return Err(SettingsError::InvalidSizeBudget);
        }
        if !AGE_WINDOW_DAYS_RANGE.contains(&self.age_window_days) {
            return Err(SettingsError::InvalidAgeWindow);
        }
        if !LEFT_PANE_PERCENT_RANGE.contains(&self.left_pane_percent) {
            return Err(SettingsError::InvalidLeftPanePercent);
        }
        if !WINDOW_WIDTH_RANGE.contains(&self.window_width) {
            return Err(SettingsError::InvalidWindowWidth);
        }
        if !WINDOW_HEIGHT_RANGE.contains(&self.window_height) {
            return Err(SettingsError::InvalidWindowHeight);
        }
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SettingsError {
    InvalidMaxEntries,
    InvalidSizeBudget,
    InvalidAgeWindow,
    InvalidLeftPanePercent,
    InvalidWindowWidth,
    InvalidWindowHeight,
}

#[cfg(test)]
mod tests {
    use super::LeftPaneMetadata;

    #[test]
    fn metadata_flags_union_and_toggle_without_duplicates() {
        let age = LeftPaneMetadata::age();
        let line_count = LeftPaneMetadata::line_count();
        let both = age.union(line_count);

        assert_eq!(LeftPaneMetadata::default(), LeftPaneMetadata::none());
        assert_eq!(LeftPaneMetadata::none().union(age), age);
        assert_eq!(both.union(age), both);
        assert!(both.contains(age));
        assert!(both.contains(line_count));
        assert!(!both.contains(LeftPaneMetadata::char_count()));
        assert!(!LeftPaneMetadata::none().contains(age));
        assert_eq!(both.without(age), line_count);
        assert_eq!(both.without(both), LeftPaneMetadata::none());
    }
}
