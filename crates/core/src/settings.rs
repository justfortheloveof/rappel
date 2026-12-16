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
pub const INTERFACE_SCALE_PERCENT_RANGE: RangeInclusive<u16> = 20..=500;
pub const INTERFACE_SCALE_DEFAULT_PERCENT: u16 = 100;
const INTERFACE_SCALE_STEP_PERCENT: u16 = 10;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum InterfaceScaleStep {
    In,
    Out,
    Reset,
}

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

/// A window's inner size in native logical pixels: device-independent window
/// pixels before Interface Scale, scaled by the OS display scale.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct WindowSize {
    pub width: u32,
    pub height: u32,
}

/// The complete set of user knobs, independent of any storage format.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Settings {
    pub keybind: Keybind,
    pub left_pane_metadata: bool,
    pub left_pane_percent: u8,
    pub right_pane_line_numbers: bool,
    pub right_pane_inventory: bool,
    pub window_width: u32,
    pub window_height: u32,
    pub max_entries: u32,
    pub size_budget: SizeBudget,
    pub age_window_days: u32,
    pub filter_mode: FilterMode,
    pub clear_filter_field: ClearFilterField,
    pub white_space_hints: bool,
    pub interface_scale_percent: u16,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            keybind: Keybind::default(),
            left_pane_metadata: false,
            left_pane_percent: 35,
            right_pane_line_numbers: true,
            right_pane_inventory: false,
            window_width: 800,
            window_height: 600,
            max_entries: 1000,
            size_budget: SizeBudget::default(),
            age_window_days: 30,
            filter_mode: FilterMode::Fuzzy,
            clear_filter_field: ClearFilterField::Always,
            white_space_hints: true,
            interface_scale_percent: INTERFACE_SCALE_DEFAULT_PERCENT,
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
        if !INTERFACE_SCALE_PERCENT_RANGE.contains(&self.interface_scale_percent) {
            return Err(SettingsError::InvalidInterfaceScalePercent);
        }
        Ok(())
    }

    /// The Interface Scale percentage after one zoom step, clamped to the
    /// setting's accepted range.
    pub fn next_interface_scale_percent(&self, step: InterfaceScaleStep) -> u16 {
        let next = match step {
            InterfaceScaleStep::In => self
                .interface_scale_percent
                .saturating_add(INTERFACE_SCALE_STEP_PERCENT),
            InterfaceScaleStep::Out => self
                .interface_scale_percent
                .saturating_sub(INTERFACE_SCALE_STEP_PERCENT),
            InterfaceScaleStep::Reset => INTERFACE_SCALE_DEFAULT_PERCENT,
        };
        next.clamp(
            *INTERFACE_SCALE_PERCENT_RANGE.start(),
            *INTERFACE_SCALE_PERCENT_RANGE.end(),
        )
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
    InvalidInterfaceScalePercent,
}
