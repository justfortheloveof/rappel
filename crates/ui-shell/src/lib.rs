//! Adapter boundary for the egui user interface.
//!
//! Widgets arrive later; this crate only holds the core state the UI presents.

use rappel_core::{History, Settings};

/// Placeholder for the shell that renders the normal and settings views.
pub struct UiShell {
    history: History,
    settings: Settings,
}

impl UiShell {
    pub fn new(history: History, settings: Settings) -> Self {
        Self { history, settings }
    }

    pub fn history(&self) -> &History {
        &self.history
    }

    pub fn settings(&self) -> &Settings {
        &self.settings
    }
}
