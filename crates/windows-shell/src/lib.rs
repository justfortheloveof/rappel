//! Adapter boundary for the Windows clipboard and global-hotkey integration.
//!
//! OS-specific code is gated behind `target_os = "windows"` so this crate
//! builds on Linux. Policy stays in `rappel-core`.

use rappel_core::Settings;

/// Placeholder for the shell that owns clipboard and hotkey OS handles.
pub struct WindowsShell {
    settings: Settings,
}

impl WindowsShell {
    pub fn new(settings: Settings) -> Self {
        Self { settings }
    }

    pub fn settings(&self) -> &Settings {
        &self.settings
    }
}

#[cfg(target_os = "windows")]
mod platform {
    // Clipboard monitor, hotkey registration and self-write echo guard.
}
