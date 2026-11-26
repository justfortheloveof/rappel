//! Translating egui key events into core commands.
//!
//! The classifier in `rappel-core` owns every decision; this module only
//! picks which egui events to surrender to it and cleans up egui's modified
//! shortcut text leak. Applying commands to the panes belongs to the
//! interaction slice; focus is applied here because it drives the outline
//! required by the window shell.

use eframe::egui::{self, Event, Key as EguiKey, Modifiers as EguiModifiers};
use rappel_core::{Key as CoreKey, KeyCommand, KeyContext, Keyboard, Modifiers as CoreModifiers};

/// A key the view surrenders to core policy instead of the filter widget.
struct CommandKey {
    egui: (EguiModifiers, EguiKey),
    core: (CoreKey, CoreModifiers),
    /// `consume_key` leaves the character of a modified shortcut behind as a
    /// `Text` event, which would otherwise be typed into the filter.
    companion_char: Option<char>,
}

fn command_keys() -> [CommandKey; 9] {
    let plain = CoreModifiers::default();
    let ctrl = CoreModifiers {
        ctrl: true,
        ..plain
    };
    let shift = CoreModifiers {
        shift: true,
        ..plain
    };
    [
        CommandKey {
            egui: (EguiModifiers::NONE, EguiKey::ArrowUp),
            core: (CoreKey::Up, plain),
            companion_char: None,
        },
        CommandKey {
            egui: (EguiModifiers::NONE, EguiKey::ArrowDown),
            core: (CoreKey::Down, plain),
            companion_char: None,
        },
        CommandKey {
            egui: (EguiModifiers::NONE, EguiKey::PageUp),
            core: (CoreKey::PageUp, plain),
            companion_char: None,
        },
        CommandKey {
            egui: (EguiModifiers::NONE, EguiKey::PageDown),
            core: (CoreKey::PageDown, plain),
            companion_char: None,
        },
        CommandKey {
            egui: (EguiModifiers::NONE, EguiKey::Enter),
            core: (CoreKey::Enter, plain),
            companion_char: None,
        },
        CommandKey {
            egui: (EguiModifiers::NONE, EguiKey::Escape),
            core: (CoreKey::Escape, plain),
            companion_char: None,
        },
        CommandKey {
            egui: (EguiModifiers::NONE, EguiKey::Tab),
            core: (CoreKey::Tab, plain),
            companion_char: None,
        },
        CommandKey {
            egui: (EguiModifiers::SHIFT, EguiKey::Tab),
            core: (CoreKey::Tab, shift),
            companion_char: None,
        },
        CommandKey {
            egui: (EguiModifiers::CTRL, EguiKey::F),
            core: (CoreKey::Char('f'), ctrl),
            companion_char: Some('f'),
        },
    ]
}

pub(crate) fn classify(
    ctx: &egui::Context,
    keyboard: &mut Keyboard,
    has_highlight: bool,
) -> Vec<KeyCommand> {
    let context = KeyContext {
        has_highlight,
        // No selected filter text until clipboard keys are wired.
        selected_bytes: 0,
    };
    let mut commands = Vec::new();

    for command_key in command_keys() {
        let (modifiers, key) = command_key.egui;
        let consumed = ctx.input_mut(|input| {
            if !input.consume_key(modifiers, key) {
                return false;
            }
            if let Some(character) = command_key.companion_char {
                discard_companion_text(input, character);
            }
            true
        });
        if consumed {
            let (key, modifiers) = command_key.core;
            commands.push(keyboard.handle(key, modifiers, context));
        }
    }
    commands
}

fn discard_companion_text(input: &mut egui::InputState, character: char) {
    let text = character.to_string();
    let position = input
        .events
        .iter()
        .position(|event| matches!(event, Event::Text(value) if value.eq_ignore_ascii_case(&text)));
    if let Some(position) = position {
        input.events.remove(position);
    }
}
