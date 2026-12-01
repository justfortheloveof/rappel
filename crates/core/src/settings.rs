//! Settings values, shipped defaults and range validation.

use std::ops::RangeInclusive;

pub const LEFT_PANE_PERCENT_RANGE: RangeInclusive<u8> = 1..=100;
/// The left-pane percent that leaves no room for the right pane at any width.
pub const HIDDEN_PERCENT: u8 = *LEFT_PANE_PERCENT_RANGE.end();
pub const WINDOW_WIDTH_RANGE: RangeInclusive<u32> = 500..=u32::MAX;
pub const WINDOW_HEIGHT_RANGE: RangeInclusive<u32> = 300..=u32::MAX;
pub const MAX_ENTRIES_RANGE: RangeInclusive<u32> = 1..=u32::MAX;
/// 1 MiB to 1 GiB.
pub const SIZE_BUDGET_BYTES_RANGE: RangeInclusive<u64> = 1_048_576..=1_073_741_824;
pub const AGE_WINDOW_DAYS_RANGE: RangeInclusive<u32> = 1..=u32::MAX;

/// The total bytes held by entry texts, not a per-entry cap.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd)]
pub struct SizeBudget(u64);

impl SizeBudget {
    pub const DEFAULT_BYTES: u64 = 10 * 1024 * 1024;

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

/// A required global shortcut in plain text form.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Keybind(String);

impl Keybind {
    pub const DEFAULT_TEXT: &'static str = "alt+backquote";

    pub fn new(value: impl Into<String>) -> Self {
        Self(value.into())
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// A whitespace-only combo is as unusable as an empty one.
    pub fn is_empty(&self) -> bool {
        self.0.trim().is_empty()
    }
}

impl Default for Keybind {
    fn default() -> Self {
        Self(Self::DEFAULT_TEXT.to_owned())
    }
}

/// Outcome of registering the saved combo with the operating system.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum KeybindRegistration {
    Registered,
    Failed,
}

/// The keybind field shown while the saved combo is being registered.
///
/// A failed registration empties the displayed value and marks the field
/// required, without discarding the combo to retry on the next launch.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct KeybindField {
    saved: Keybind,
    registration: KeybindRegistration,
}

impl KeybindField {
    pub fn new(saved: Keybind) -> Self {
        Self {
            saved,
            registration: KeybindRegistration::Registered,
        }
    }

    /// Starts failed when a saved combo was rejected on launch.
    pub fn failed(saved: Keybind) -> Self {
        Self {
            saved,
            registration: KeybindRegistration::Failed,
        }
    }

    /// The saved combo, retained even while the field displays nothing.
    pub fn saved(&self) -> &Keybind {
        &self.saved
    }

    /// Empty while registration failed, so the field shows its placeholder.
    pub fn displayed(&self) -> &str {
        match self.registration {
            KeybindRegistration::Registered => self.saved.as_str(),
            KeybindRegistration::Failed => "",
        }
    }

    pub fn is_required(&self) -> bool {
        self.registration == KeybindRegistration::Failed
    }

    /// Records the outcome of registering the saved combo.
    ///
    /// Rebinding leaves this state alone: only a successful registration
    /// clears it, so a rejected combo keeps the required field visible.
    pub fn set_registration(&mut self, registration: KeybindRegistration) {
        self.registration = registration;
    }

    /// Accepts a non-empty rebind; the caller persists and registers it.
    pub fn rebind(&mut self, combo: impl Into<String>) -> Result<(), SettingsError> {
        let keybind = Keybind::new(combo);
        if keybind.is_empty() {
            return Err(SettingsError::EmptyKeybind);
        }
        self.saved = keybind;
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum FilterMode {
    Fuzzy,
    Substring,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum LeftPaneMetadata {
    None,
    Age,
    CharCount,
    Both,
}

/// The hintable whitespace runs selected for display.
///
/// A set of flags rather than a second enum: `All` is simply every flag and
/// `None` is empty, so a multi-select can toggle one flag without tracking an
/// exclusive mode separately.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct WhiteSpaceHints(u8);

impl WhiteSpaceHints {
    const WHITE_SPACE_ONLY: u8 = 1 << 0;
    const LEADING_WHITE_SPACE: u8 = 1 << 1;
    const TRAILING_WHITE_SPACE: u8 = 1 << 2;
    const CONSECUTIVE_WHITE_SPACE: u8 = 1 << 3;
    const ALL_FLAGS: u8 = Self::WHITE_SPACE_ONLY
        | Self::LEADING_WHITE_SPACE
        | Self::TRAILING_WHITE_SPACE
        | Self::CONSECUTIVE_WHITE_SPACE;

    pub const fn none() -> Self {
        Self(0)
    }

    pub const fn all() -> Self {
        Self(Self::ALL_FLAGS)
    }

    pub const fn white_space_only() -> Self {
        Self(Self::WHITE_SPACE_ONLY)
    }

    pub const fn leading_white_space() -> Self {
        Self(Self::LEADING_WHITE_SPACE)
    }

    pub const fn trailing_white_space() -> Self {
        Self(Self::TRAILING_WHITE_SPACE)
    }

    pub const fn consecutive_white_space() -> Self {
        Self(Self::CONSECUTIVE_WHITE_SPACE)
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

impl Default for WhiteSpaceHints {
    fn default() -> Self {
        Self::all()
    }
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
    pub window_width: u32,
    pub window_height: u32,
    pub max_entries: u32,
    pub size_budget: SizeBudget,
    pub age_window_days: u32,
    pub filter_mode: FilterMode,
    pub white_space_hints: WhiteSpaceHints,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            keybind: Keybind::default(),
            left_pane_metadata: LeftPaneMetadata::None,
            left_pane_percent: 34,
            window_width: 800,
            window_height: 600,
            max_entries: 1000,
            size_budget: SizeBudget::default(),
            age_window_days: 30,
            filter_mode: FilterMode::Fuzzy,
            white_space_hints: WhiteSpaceHints::all(),
        }
    }
}

impl Settings {
    pub fn validate(&self) -> Result<(), SettingsError> {
        if self.keybind.is_empty() {
            return Err(SettingsError::EmptyKeybind);
        }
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
    EmptyKeybind,
    InvalidMaxEntries,
    InvalidSizeBudget,
    InvalidAgeWindow,
    InvalidLeftPanePercent,
    InvalidWindowWidth,
    InvalidWindowHeight,
}

#[cfg(test)]
mod tests {
    use super::WhiteSpaceHints;

    #[test]
    fn hint_flags_union_and_toggle_without_duplicates() {
        let leading = WhiteSpaceHints::leading_white_space();
        let trailing = WhiteSpaceHints::trailing_white_space();
        let both = leading.union(trailing);

        assert_eq!(WhiteSpaceHints::default(), WhiteSpaceHints::all());
        assert_eq!(WhiteSpaceHints::none().union(leading), leading);
        assert_eq!(both.union(leading), both);
        assert!(both.contains(leading));
        assert!(both.contains(trailing));
        assert!(!both.contains(WhiteSpaceHints::white_space_only()));
        assert!(!WhiteSpaceHints::none().contains(leading));
        assert_eq!(both.without(leading), trailing);
        assert_eq!(both.without(both), WhiteSpaceHints::none());
    }
}
