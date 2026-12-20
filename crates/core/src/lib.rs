//! Platform-independent policy for Rappel.
//!
//! Everything decision-bearing lives here. Adapters translate operating-system
//! and GUI events into these plain types; no clipboard, keybind or UI crate is
//! visible from this crate. Settings persistence is the one deliberate
//! exception: the store owns file I/O and serialisation so callers load and
//! save settings through this same interface.

mod commands;
mod content;
mod filter;
mod history;
mod keybind;
mod native_shell;
mod picker;
mod placement;
mod restore;
mod settings;
mod settings_keeper;
mod settings_store;

pub use commands::{
    AppAction, Focus, FocusDirection, Key, KeyCommand, KeyContext, Keyboard, Modifiers, Navigation,
};
pub use content::{
    Bundle, CapturedContent, ContentFingerprint, FingerprintBuilder, FormatRole, Kind,
    READ_CEILING, Representation,
};
pub use filter::MatchRange;
pub use history::{Capture, Entry, EntryId, Promotion, RecencyTime};
pub use keybind::{Keybind, KeybindKey, KeybindModifiers, KeybindParseError, KeybindRegistration};
pub use native_shell::{NativeShell, ShellError, WakeSignal};
pub use picker::{Picker, PickerResult, SelectionRequest};
pub use placement::{CursorMonitor, Point, Size, WorkArea, placement};
pub use restore::RestoreOutcome;
pub use settings::{
    AGE_WINDOW_DAYS_RANGE, ClearFilterField, FilterMode, HIDDEN_PERCENT,
    INTERFACE_SCALE_DEFAULT_PERCENT, INTERFACE_SCALE_PERCENT_RANGE, InterfaceScaleStep,
    LEFT_PANE_PERCENT_RANGE, MAX_ENTRIES_RANGE, SIZE_BUDGET_BYTES_RANGE, Settings, SettingsError,
    SizeBudget, WINDOW_HEIGHT_RANGE, WINDOW_WIDTH_RANGE, WindowSize,
};
pub use settings_keeper::{KeybindChange, SettingChange, SettingsEffects, SettingsKeeper};
pub use settings_store::{SettingsStore, SettingsStoreError};
