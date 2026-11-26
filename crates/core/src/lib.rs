//! Platform-independent policy for Rappel.
//!
//! Everything decision-bearing lives here. Adapters translate operating-system
//! and GUI events into these plain types; no OS, clipboard, hotkey or UI crate
//! is visible from this crate.

mod commands;
mod filter;
mod history;
mod settings;

pub use commands::{
    AppAction, ClipboardWrite, Focus, FocusDirection, Key, KeyCommand, KeyContext, Keyboard,
    Modifiers, Navigation,
};
pub use filter::{Filter, FilterResult, MatchRange};
pub use history::{
    Capture, Duplicate, Entry, History, HistoryLimits, Promotion, RecencyTime, Selection,
    SelectionError,
};
pub use settings::{
    FilterMode, Hotkey, LeftPaneMetadata, MAX_LEFT_PANE_PERCENT, MAX_WINDOW_HEIGHT,
    MAX_WINDOW_WIDTH, MIN_AGE_WINDOW_DAYS, MIN_LEFT_PANE_PERCENT, MIN_MAX_ENTRIES,
    MIN_SIZE_BUDGET_BYTES, MIN_WINDOW_HEIGHT, MIN_WINDOW_WIDTH, Settings, SettingsError,
    SizeBudget,
};
