//! The one owner of the settings values, their file and the Keybind field.

use crate::settings::{
    FilterMode, HIDDEN_PERCENT, Keybind, KeybindField, KeybindRegistration, LeftPaneMetadata,
    Settings, SettingsError, SizeBudget, WhiteSpaceHints, WindowSize,
};
use crate::settings_store::{SettingsStore, SettingsStoreError};

/// One user-facing change to a single setting.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum SettingChange {
    Metadata(LeftPaneMetadata),
    WhiteSpaceHints(WhiteSpaceHints),
    FilterMode(FilterMode),
    LeftPanePercent(u8),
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
}

impl SettingChange {
    fn write_to(self, settings: &mut Settings) {
        match self {
            Self::Metadata(metadata) => settings.left_pane_metadata = metadata,
            Self::WhiteSpaceHints(hints) => settings.white_space_hints = hints,
            Self::FilterMode(mode) => settings.filter_mode = mode,
            Self::LeftPanePercent(percent) => settings.left_pane_percent = percent,
            Self::WindowSize { width, height } | Self::WindowResized { width, height } => {
                settings.window_width = width;
                settings.window_height = height;
            }
            Self::MaxEntries(max) => settings.max_entries = max,
            Self::SizeBudget(budget) => settings.size_budget = budget,
            Self::AgeWindowDays(days) => settings.age_window_days = days,
            Self::Keybind(keybind) => settings.keybind = keybind,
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
    /// The settings stay applied in memory even when saving them failed.
    pub save_error: Option<SettingsStoreError>,
}

/// The only copy of the settings: every change goes through `apply` or
/// `restore_defaults` and comes back as effects for the caller to carry out.
pub struct SettingsKeeper {
    settings: Settings,
    store: Option<SettingsStore>,
    keybind_field: KeybindField,
    /// Kept in memory only: a restart with the right pane hidden forgets it.
    restore_left_pane_percent: u8,
}

impl SettingsKeeper {
    /// The stored settings, or shipped defaults without a store.
    pub fn load(store: Option<SettingsStore>) -> Self {
        let settings = store.as_ref().map(SettingsStore::load).unwrap_or_default();
        Self::new(settings, store)
    }

    pub fn new(settings: Settings, store: Option<SettingsStore>) -> Self {
        let keybind_field = KeybindField::new(settings.keybind.clone());
        let mut keeper = Self {
            settings,
            store,
            keybind_field,
            restore_left_pane_percent: Settings::default().left_pane_percent,
        };
        keeper.remember_left_pane_percent();
        keeper
    }

    /// Validates, applies and persists one change. An invalid value changes
    /// and saves nothing; an unchanged one is not written. A form size always
    /// asks for a resize and a keybind always for a rebind, so recapturing the
    /// same combo retries a failed registration.
    pub fn apply(&mut self, change: SettingChange) -> Result<SettingsEffects, SettingsError> {
        let resizes = matches!(change, SettingChange::WindowSize { .. });
        let rebinds = matches!(change, SettingChange::Keybind(_));
        let mut candidate = self.settings.clone();
        change.write_to(&mut candidate);
        candidate.validate()?;
        let previous = std::mem::replace(&mut self.settings, candidate);
        self.remember_left_pane_percent();
        let changed = previous != self.settings;
        Ok(SettingsEffects {
            resize: resizes.then(|| self.window_size()),
            rebind: rebinds.then(|| self.rebind_from(previous.keybind)),
            save_error: if changed { self.save() } else { None },
        })
    }

    /// Resets every knob, always saving and always asking for both the
    /// default window size and the default keybind.
    pub fn restore_defaults(&mut self) -> SettingsEffects {
        let previous = std::mem::take(&mut self.settings);
        self.remember_left_pane_percent();
        SettingsEffects {
            resize: Some(self.window_size()),
            rebind: Some(self.rebind_from(previous.keybind)),
            save_error: self.save(),
        }
    }

    /// Records the outcome of registering the saved combo with the OS.
    pub fn report_registration(&mut self, registration: KeybindRegistration) {
        self.keybind_field.set_registration(registration);
    }

    pub fn values(&self) -> &Settings {
        &self.settings
    }

    pub fn keybind_field(&self) -> &KeybindField {
        &self.keybind_field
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

    /// Shows the current combo as registered until the OS reports otherwise.
    fn rebind_from(&mut self, previous: Keybind) -> KeybindChange {
        let current = self.settings.keybind.clone();
        self.keybind_field = KeybindField::new(current.clone());
        KeybindChange { previous, current }
    }

    fn window_size(&self) -> WindowSize {
        WindowSize {
            width: self.settings.window_width,
            height: self.settings.window_height,
        }
    }

    fn save(&self) -> Option<SettingsStoreError> {
        self.store.as_ref()?.save(&self.settings).err()
    }
}
