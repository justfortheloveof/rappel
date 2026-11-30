//! Platform-independent policy for Rappel.
//!
//! Everything decision-bearing lives here. Adapters translate operating-system
//! and GUI events into these plain types; no clipboard, keybind or UI crate is
//! visible from this crate. Settings persistence is the one deliberate
//! exception: the store owns file I/O and serialisation so callers load and
//! save settings through this same interface.

mod commands;
mod filter;
mod history;
mod picker;
mod settings;
mod settings_keeper;
mod settings_store;

pub use commands::{
    AppAction, ClipboardWrite, Focus, FocusDirection, Key, KeyCommand, KeyContext, Keyboard,
    Modifiers, Navigation,
};
pub use filter::MatchRange;
pub use history::{Capture, Entry, EntryId, Promotion, RecencyTime};
pub use picker::{Picker, PickerResult};
pub use settings::{
    FilterMode, Keybind, KeybindField, KeybindRegistration, LeftPaneMetadata,
    MAX_LEFT_PANE_PERCENT, MIN_AGE_WINDOW_DAYS, MIN_LEFT_PANE_PERCENT, MIN_MAX_ENTRIES,
    MIN_SIZE_BUDGET_BYTES, MIN_WINDOW_HEIGHT, MIN_WINDOW_WIDTH, Settings, SettingsError,
    SizeBudget, WhiteSpaceHints, WindowSize,
};
pub use settings_keeper::{KeybindChange, SettingChange, SettingsEffects, SettingsKeeper};
pub use settings_store::{SettingsStore, SettingsStoreError};
