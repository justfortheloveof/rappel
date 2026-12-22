//! Shared imports and fixtures for the ui-shell unit tests.

use std::time::Duration;

use eframe::egui::{Event, Modifiers, Rect, ViewportCommand, pos2};

use rappel_core::Capture;

use rappel_core::{
    AppAction, ClearFilterField, CursorMonitor, FilterMode, Focus, Keybind, KeybindChange,
    KeybindKey, KeybindModifiers, KeybindRegistration, SettingsKeeper, WorkArea,
};

use crate::controls::GEAR_GLYPH;
use crate::format::{HINT_GLYPH, TAB_HINT_GLYPH};
use crate::layout::{Grip, PaneGesture};

use super::settings_form::NumberField;
use super::settings_view::SettingsEvent;
use super::{
    ACCENT, FrameEvents, PaneEvent, RecencyTime, RowMeasure, Settings, Step, UiShell,
    VisibilityCommand, install_fonts,
};

pub(crate) mod harness;
mod highlight_tests;
mod image_preview_tests;
mod render_tests;
mod shell_tests;
mod splash_tests;
mod style_tests;

fn settle_launch(shell: &mut UiShell) {
    shell.launch = crate::launch::test_support::picker();
}

fn restart_first_frame(shell: &mut UiShell) {
    shell.launch = crate::launch::Launch::new();
}

/// A shell past its first frame, so the one-shot summon cannot perturb
/// the viewport commands a test is asserting.
fn settled_shell() -> UiShell {
    let mut shell = UiShell::new(SettingsKeeper::load(None));
    settle_launch(&mut shell);
    shell
}

fn window_rect() -> Rect {
    Rect::from_min_size(pos2(0.0, 0.0), eframe::egui::vec2(800.0, 600.0))
}

/// The Linux first-frame launch keeps an initial focus command; Windows does not.
fn first_frame_focus() -> Vec<ViewportCommand> {
    #[cfg(not(target_os = "windows"))]
    {
        vec![ViewportCommand::Focus]
    }
    #[cfg(target_os = "windows")]
    {
        Vec::new()
    }
}
