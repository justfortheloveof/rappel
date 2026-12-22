//! The one owner of the settings values, their file and the keybind
//! registration state.

use crate::keybind::{Keybind, KeybindRegistration};
use crate::settings::{
    ClearFilterField, FilterMode, HIDDEN_PERCENT, Settings, SettingsError, SizeBudget, WindowSize,
};
use crate::settings_store::{SettingsStore, SettingsStoreError};

/// One user-facing change to a single setting.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum SettingChange {
    Metadata(bool),
    WhiteSpaceHints(bool),
    FilterMode(FilterMode),
    ClearFilterField(ClearFilterField),
    LeftPanePercent(u8),
    RightPaneLineNumbers(bool),
    RightPaneInventory(bool),
    /// A size chosen in the form, which the window must be resized to.
    WindowSize {
        width: u32,
        height: u32,
    },
    /// A size the user already gave the window; recorded only.
    WindowResized {
        width: u32,
        height: u32,
    },
    MaxEntries(u32),
    SizeBudget(SizeBudget),
    AgeWindowDays(u32),
    Keybind(Keybind),
    InterfaceScalePercent(u16),
}

impl SettingChange {
    fn write_to(self, settings: &mut Settings) {
        match self {
            Self::Metadata(visible) => settings.left_pane_metadata = visible,
            Self::WhiteSpaceHints(visible) => settings.white_space_hints = visible,
            Self::FilterMode(mode) => settings.filter_mode = mode,
            Self::ClearFilterField(choice) => settings.clear_filter_field = choice,
            Self::LeftPanePercent(percent) => settings.left_pane_percent = percent,
            Self::RightPaneLineNumbers(visible) => settings.right_pane_line_numbers = visible,
            Self::RightPaneInventory(visible) => settings.right_pane_inventory = visible,
            Self::WindowSize { width, height } | Self::WindowResized { width, height } => {
                settings.window_width = width;
                settings.window_height = height;
            }
            Self::MaxEntries(max) => settings.max_entries = max,
            Self::SizeBudget(budget) => settings.size_budget = budget,
            Self::AgeWindowDays(days) => settings.age_window_days = days,
            Self::Keybind(keybind) => settings.keybind = keybind,
            Self::InterfaceScalePercent(percent) => settings.interface_scale_percent = percent,
        }
    }
}

/// A keybind change the OS adapter must apply: unregister, then register.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct KeybindChange {
    pub previous: Keybind,
    pub current: Keybind,
}

/// What the caller must carry out after a change.
#[derive(Debug, Default)]
pub struct SettingsEffects {
    /// The window size to resize to, without reporting it back as a change.
    pub resize: Option<WindowSize>,
    pub rebind: Option<KeybindChange>,
    pub interface_scale_percent: Option<u16>,
}

/// The only copy of the settings: every change goes through `apply` or
/// `restore_defaults` and comes back as effects for the caller to carry out.
pub struct SettingsKeeper {
    settings: Settings,
    store: Option<SettingsStore>,
    keybind_registration: KeybindRegistration,
    /// Kept in memory only: a restart with the right pane hidden forgets it.
    restore_left_pane_percent: u8,
    dirty: bool,
}

impl SettingsKeeper {
    /// The stored settings, or shipped defaults without a store.
    pub fn load(store: Option<SettingsStore>) -> Self {
        let settings = store.as_ref().map(SettingsStore::load).unwrap_or_default();
        Self::new(settings, store)
    }

    pub fn new(settings: Settings, store: Option<SettingsStore>) -> Self {
        let mut keeper = Self {
            settings,
            store,
            keybind_registration: KeybindRegistration::Registered,
            restore_left_pane_percent: Settings::default().left_pane_percent,
            dirty: false,
        };
        keeper.remember_left_pane_percent();
        keeper
    }

    /// Validates and applies one change in memory, marking the settings dirty
    /// when the values actually changed. An invalid value changes nothing; an
    /// unchanged one leaves dirty state untouched. A form size always asks
    /// for a resize and a keybind always for a rebind, so recapturing the same
    /// combo retries a failed registration.
    pub fn apply(&mut self, change: SettingChange) -> Result<SettingsEffects, SettingsError> {
        let resizes = matches!(change, SettingChange::WindowSize { .. });
        let rebinds = matches!(change, SettingChange::Keybind(_));
        let rescales = matches!(change, SettingChange::InterfaceScalePercent(_));
        let mut candidate = self.settings.clone();
        change.write_to(&mut candidate);
        candidate.validate()?;
        let previous = std::mem::replace(&mut self.settings, candidate);
        self.remember_left_pane_percent();
        self.mark_dirty_if_changed(&previous);
        Ok(SettingsEffects {
            resize: resizes.then(|| self.window_size()),
            rebind: rebinds.then(|| self.rebind_from(previous.keybind)),
            interface_scale_percent: rescales.then_some(self.settings.interface_scale_percent),
        })
    }

    /// Saves dirty settings to the store, if any. A clean keeper or one
    /// without a store is a no-op; a failed save keeps the settings dirty for
    /// a later retry.
    pub fn flush(&mut self) -> Result<(), SettingsStoreError> {
        if !self.dirty {
            return Ok(());
        }
        let Some(store) = &self.store else {
            return Ok(());
        };
        store.save(&self.settings)?;
        self.dirty = false;
        Ok(())
    }

    /// Resets every knob and asks for the default window size and keybind.
    pub fn restore_defaults(&mut self) -> SettingsEffects {
        let previous = std::mem::take(&mut self.settings);
        self.remember_left_pane_percent();
        self.mark_dirty_if_changed(&previous);
        SettingsEffects {
            resize: Some(self.window_size()),
            rebind: Some(self.rebind_from(previous.keybind)),
            interface_scale_percent: Some(self.settings.interface_scale_percent),
        }
    }

    /// Records the outcome of registering the saved combo with the OS.
    pub fn report_registration(&mut self, registration: KeybindRegistration) {
        self.keybind_registration = registration;
    }

    pub fn values(&self) -> &Settings {
        &self.settings
    }

    pub fn keybind_registration(&self) -> KeybindRegistration {
        self.keybind_registration
    }

    /// The left-pane percent that shows the right pane again: the last one
    /// that left it room, or the default when there was none.
    pub fn restore_left_pane_percent(&self) -> u8 {
        self.restore_left_pane_percent
    }

    fn remember_left_pane_percent(&mut self) {
        if self.settings.left_pane_percent < HIDDEN_PERCENT {
            self.restore_left_pane_percent = self.settings.left_pane_percent;
        }
    }

    fn mark_dirty_if_changed(&mut self, previous: &Settings) {
        if previous != &self.settings {
            self.dirty = true;
        }
    }

    fn rebind_from(&self, previous: Keybind) -> KeybindChange {
        KeybindChange {
            previous,
            current: self.settings.keybind,
        }
    }

    fn window_size(&self) -> WindowSize {
        WindowSize {
            width: self.settings.window_width,
            height: self.settings.window_height,
        }
    }
}
