//! Settings values, shipped defaults and range validation.

pub const MIN_MAX_ENTRIES: u32 = 1;
pub const MIN_SIZE_BUDGET_BYTES: u64 = 1;
pub const MIN_AGE_WINDOW_DAYS: u32 = 1;
pub const MIN_LEFT_PANE_PERCENT: u8 = 1;
pub const MAX_LEFT_PANE_PERCENT: u8 = 100;
pub const MIN_WINDOW_WIDTH: u32 = 320;
pub const MIN_WINDOW_HEIGHT: u32 = 300;
pub const MAX_WINDOW_WIDTH: u32 = 1200;
pub const MAX_WINDOW_HEIGHT: u32 = 1000;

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
pub struct Hotkey(String);

impl Hotkey {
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

impl Default for Hotkey {
    fn default() -> Self {
        Self(Self::DEFAULT_TEXT.to_owned())
    }
}

/// Outcome of registering the saved combo with the operating system.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum HotkeyRegistration {
    Registered,
    Failed,
}

/// The hotkey field shown while the saved combo is being registered.
///
/// A failed registration empties the displayed value and marks the field
/// required, without discarding the combo to retry on the next launch.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct HotkeyField {
    saved: Hotkey,
    registration: HotkeyRegistration,
}

impl HotkeyField {
    pub fn new(saved: Hotkey) -> Self {
        Self {
            saved,
            registration: HotkeyRegistration::Registered,
        }
    }

    /// Starts failed when a saved combo was rejected on launch.
    pub fn failed(saved: Hotkey) -> Self {
        Self {
            saved,
            registration: HotkeyRegistration::Failed,
        }
    }

    /// The saved combo, retained even while the field displays nothing.
    pub fn saved(&self) -> &Hotkey {
        &self.saved
    }

    /// Empty while registration failed, so the field shows its placeholder.
    pub fn displayed(&self) -> &str {
        match self.registration {
            HotkeyRegistration::Registered => self.saved.as_str(),
            HotkeyRegistration::Failed => "",
        }
    }

    pub fn is_required(&self) -> bool {
        self.registration == HotkeyRegistration::Failed
    }

    /// Records the outcome of registering the saved combo.
    ///
    /// Rebinding leaves this state alone: only a successful registration
    /// clears it, so a rejected combo keeps the required field visible.
    pub fn set_registration(&mut self, registration: HotkeyRegistration) {
        self.registration = registration;
    }

    /// Accepts a non-empty rebind; the caller persists and registers it.
    pub fn rebind(&mut self, combo: impl Into<String>) -> Result<(), SettingsError> {
        let hotkey = Hotkey::new(combo);
        if hotkey.is_empty() {
            return Err(SettingsError::EmptyHotkey);
        }
        self.saved = hotkey;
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

/// The complete set of user knobs, independent of any storage format.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Settings {
    pub hotkey: Hotkey,
    pub left_pane_metadata: LeftPaneMetadata,
    pub left_pane_percent: u8,
    pub window_width: u32,
    pub window_height: u32,
    pub max_entries: u32,
    pub size_budget: SizeBudget,
    pub age_window_days: u32,
    pub filter_mode: FilterMode,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            hotkey: Hotkey::default(),
            left_pane_metadata: LeftPaneMetadata::None,
            left_pane_percent: 34,
            window_width: 800,
            window_height: 600,
            max_entries: 1000,
            size_budget: SizeBudget::default(),
            age_window_days: 30,
            filter_mode: FilterMode::Fuzzy,
        }
    }
}

impl Settings {
    pub fn validate(&self) -> Result<(), SettingsError> {
        if self.hotkey.is_empty() {
            return Err(SettingsError::EmptyHotkey);
        }
        if self.max_entries < MIN_MAX_ENTRIES {
            return Err(SettingsError::InvalidMaxEntries);
        }
        if self.size_budget.bytes() < MIN_SIZE_BUDGET_BYTES {
            return Err(SettingsError::InvalidSizeBudget);
        }
        if self.age_window_days < MIN_AGE_WINDOW_DAYS {
            return Err(SettingsError::InvalidAgeWindow);
        }
        if !(MIN_LEFT_PANE_PERCENT..=MAX_LEFT_PANE_PERCENT).contains(&self.left_pane_percent) {
            return Err(SettingsError::InvalidLeftPanePercent);
        }
        if !(MIN_WINDOW_WIDTH..=MAX_WINDOW_WIDTH).contains(&self.window_width) {
            return Err(SettingsError::InvalidWindowWidth);
        }
        if !(MIN_WINDOW_HEIGHT..=MAX_WINDOW_HEIGHT).contains(&self.window_height) {
            return Err(SettingsError::InvalidWindowHeight);
        }
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SettingsError {
    EmptyHotkey,
    InvalidMaxEntries,
    InvalidSizeBudget,
    InvalidAgeWindow,
    InvalidLeftPanePercent,
    InvalidWindowWidth,
    InvalidWindowHeight,
}
