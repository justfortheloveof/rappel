//! Shared imports and fixtures for the ui-shell unit tests.

use std::time::Duration;

use eframe::egui::{Event, Modifiers, Rect, ViewportCommand, pos2};

use rappel_core::Capture;

use rappel_core::{
    AppAction, ClearFilterField, CursorMonitor, FilterMode, Focus, Keybind, KeybindChange,
    KeybindKey, KeybindModifiers, KeybindRegistration, SettingsKeeper, WorkArea,
};

use crate::format::{HINT_GLYPH, TAB_HINT_GLYPH};

use super::settings_form::NumberField;
use super::settings_view::SettingsEvent;
use super::{
    ACCENT, FrameEvents, GEAR_GLYPH, PaneEvent, PaneGesture, RecencyTime, RowMeasure, Settings,
    Step, UiShell, VisibilityCommand, install_fonts,
};

mod accent_tests;
pub(crate) mod harness;
mod highlight_tests;
mod image_preview_tests;
mod render_tests;
mod shell_tests;
mod splash_tests;
mod style_tests;

/// A shell past its first frame, so the one-shot summon cannot perturb
/// the viewport commands a test is asserting.
fn settled_shell() -> UiShell {
    let mut shell = UiShell::new(SettingsKeeper::load(None));
    shell.first_frame = false;
    shell
}

fn window_rect() -> Rect {
    Rect::from_min_size(pos2(0.0, 0.0), eframe::egui::vec2(800.0, 600.0))
}
