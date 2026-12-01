//! Translating egui events into core commands.
//!
//! Core's classifier owns every keyboard decision; this module maps the
//! frame's events to its keys, applies the verdict to those events and hands
//! back the actions to carry out. Native filter edits stay in the event list
//! for egui's `TextEdit`.

use eframe::egui::{Event, Key as EguiKey, Modifiers as EguiModifiers};
use rappel_core::{
    AppAction, Key as CoreKey, KeyCommand, KeyContext, Keyboard, Modifiers as CoreModifiers,
};

/// What core claimed from this frame's keyboard events.
pub(crate) struct Routed {
    pub actions: Vec<AppAction>,
    /// A filter edit other than Copy or Cut passed through this frame, so the
    /// query is the text selected most recently and a label selection goes.
    pub clear_label_selection: bool,
}

/// Applies core's verdict to every keyboard event on the normal screen.
///
/// Action and ignored events are removed; filter edits stay for the widget.
pub(crate) fn route(
    events: &mut Vec<Event>,
    keyboard: &mut Keyboard,
    context: KeyContext,
) -> Routed {
    let mut actions = Vec::new();
    let mut clear_label_selection = false;
    let mut index = 0;
    while index < events.len() {
        let Some(input) = key_input(&events[index]) else {
            index += 1;
            continue;
        };
        match keyboard.handle(input.key, input.modifiers, context) {
            KeyCommand::Action(action) => actions.push(action),
            KeyCommand::FilterEdit => {
                // Copy and Cut act on the query selection without invalidating
                // a label one; every other filter edit supersedes it.
                if !matches!(input.key, CoreKey::Copy | CoreKey::Cut) {
                    clear_label_selection = true;
                }
                index += 1;
                continue;
            }
            KeyCommand::Ignored => {}
        }
        events.remove(index);
        discard_companion_text(events, index, input.companion);
    }
    Routed {
        actions,
        clear_label_selection,
    }
}

/// A key event reduced to what core classifies, plus the character egui may
/// have left behind as a `Text` event after the key press.
struct KeyInput {
    key: CoreKey,
    modifiers: CoreModifiers,
    companion: Option<char>,
}

impl KeyInput {
    fn new(key: CoreKey) -> Self {
        Self {
            key,
            modifiers: CoreModifiers::default(),
            companion: None,
        }
    }
}

fn key_input(event: &Event) -> Option<KeyInput> {
    match event {
        Event::Key {
            key,
            pressed: true,
            modifiers,
            ..
        } => Some(KeyInput {
            key: core_key(*key),
            modifiers: core_modifiers(*modifiers),
            companion: typed_char(*key),
        }),
        Event::Copy => Some(KeyInput::new(CoreKey::Copy)),
        Event::Cut => Some(KeyInput::new(CoreKey::Cut)),
        Event::Paste(_) => Some(KeyInput::new(CoreKey::Paste)),
        Event::Text(_) | Event::Ime(_) => Some(KeyInput::new(CoreKey::Text)),
        _ => None,
    }
}

fn core_modifiers(modifiers: EguiModifiers) -> CoreModifiers {
    CoreModifiers {
        ctrl: modifiers.ctrl || modifiers.command || modifiers.mac_cmd,
        shift: modifiers.shift,
        alt: modifiers.alt,
    }
}

fn core_key(key: EguiKey) -> CoreKey {
    match key {
        EguiKey::Enter => CoreKey::Enter,
        EguiKey::Escape => CoreKey::Escape,
        EguiKey::Tab => CoreKey::Tab,
        EguiKey::ArrowUp => CoreKey::Up,
        EguiKey::ArrowDown => CoreKey::Down,
        EguiKey::ArrowLeft => CoreKey::Left,
        EguiKey::ArrowRight => CoreKey::Right,
        EguiKey::PageUp => CoreKey::PageUp,
        EguiKey::PageDown => CoreKey::PageDown,
        EguiKey::Home => CoreKey::Home,
        EguiKey::End => CoreKey::End,
        EguiKey::Backspace => CoreKey::Backspace,
        EguiKey::Delete => CoreKey::Delete,
        EguiKey::Insert => CoreKey::Insert,
        EguiKey::Copy => CoreKey::Copy,
        EguiKey::Cut => CoreKey::Cut,
        EguiKey::Paste => CoreKey::Paste,
        _ => function_number(key).map_or_else(
            || typed_char(key).map_or(CoreKey::Other, CoreKey::Char),
            CoreKey::Function,
        ),
    }
}

fn function_number(key: EguiKey) -> Option<u8> {
    key.name()
        .strip_prefix('F')
        .filter(|digits| digits.bytes().all(|byte| byte.is_ascii_digit()))
        .and_then(|digits| digits.parse().ok())
}

/// The character a named key types, if any. It also names the `Text` event egui
/// can leave behind when a modified key press is consumed.
fn typed_char(key: EguiKey) -> Option<char> {
    let character = match key {
        EguiKey::Space => ' ',
        EguiKey::Colon => ':',
        EguiKey::Comma => ',',
        EguiKey::Backslash => '\\',
        EguiKey::Slash => '/',
        EguiKey::Pipe => '|',
        EguiKey::Questionmark => '?',
        EguiKey::Exclamationmark => '!',
        EguiKey::OpenBracket => '[',
        EguiKey::CloseBracket => ']',
        EguiKey::OpenCurlyBracket => '{',
        EguiKey::CloseCurlyBracket => '}',
        EguiKey::Backtick => '`',
        EguiKey::Minus => '-',
        EguiKey::Period => '.',
        EguiKey::Plus => '+',
        EguiKey::Equals => '=',
        EguiKey::Semicolon => ';',
        EguiKey::Quote => '\'',
        _ => {
            // egui names letters and digits with a single ASCII character.
            let mut name = key.name().chars();
            return match (name.next(), name.next()) {
                (Some(c), None) if c.is_ascii_alphanumeric() => Some(c.to_ascii_lowercase()),
                _ => None,
            };
        }
    };
    Some(character)
}

fn discard_companion_text(events: &mut Vec<Event>, index: usize, companion: Option<char>) {
    let Some(character) = companion else {
        return;
    };
    let is_companion = matches!(
        events.get(index),
        Some(Event::Text(text)) if text.to_lowercase() == character.to_lowercase().to_string()
    );
    if is_companion {
        events.remove(index);
    }
}

#[cfg(test)]
mod tests {
    use eframe::egui::{Event, ImeEvent, Key as EguiKey, Modifiers as EguiModifiers};
    use rappel_core::{AppAction, KeyContext, Keyboard, Modifiers, Navigation};

    use super::route;

    fn press(key: EguiKey, modifiers: EguiModifiers) -> Event {
        Event::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers,
        }
    }

    fn gear_focused() -> Keyboard {
        let mut keyboard = Keyboard::new();
        keyboard.handle(
            rappel_core::Key::Tab,
            Modifiers::default(),
            KeyContext::default(),
        );
        keyboard
    }

    #[test]
    fn an_ignored_key_and_its_companion_text_are_removed() {
        let mut events = vec![
            press(EguiKey::A, EguiModifiers::ALT),
            Event::Text("a".to_owned()),
        ];

        let routed = route(&mut events, &mut Keyboard::new(), KeyContext::default());

        assert!(routed.actions.is_empty());
        assert!(events.is_empty());
    }

    #[test]
    fn filter_edits_stay_for_the_widget() {
        let mut events = vec![
            press(EguiKey::A, EguiModifiers::NONE),
            Event::Text("a".to_owned()),
            press(EguiKey::Backspace, EguiModifiers::CTRL),
            press(
                EguiKey::ArrowLeft,
                EguiModifiers::CTRL | EguiModifiers::SHIFT,
            ),
            press(EguiKey::A, EguiModifiers::CTRL),
            Event::Copy,
            Event::Cut,
            Event::Paste("line\nbreak".to_owned()),
        ];
        let expected = events.clone();

        let routed = route(&mut events, &mut Keyboard::new(), KeyContext::default());

        assert!(routed.actions.is_empty());
        assert_eq!(events, expected);
    }

    #[test]
    fn gear_focus_removes_text_ime_and_clipboard_events() {
        let mut events = vec![
            Event::Text("typed".to_owned()),
            Event::Ime(ImeEvent::Commit("composition".to_owned())),
            Event::Copy,
            Event::Cut,
            Event::Paste("pasted".to_owned()),
        ];

        let routed = route(&mut events, &mut gear_focused(), KeyContext::default());

        assert!(routed.actions.is_empty());
        assert!(events.is_empty());
    }

    #[test]
    fn action_keys_are_removed_and_returned_in_order() {
        let context = KeyContext {
            has_highlight: true,
        };
        let mut events = vec![
            press(EguiKey::ArrowUp, EguiModifiers::NONE),
            press(EguiKey::F, EguiModifiers::CTRL),
            Event::Text("f".to_owned()),
            press(EguiKey::Enter, EguiModifiers::NONE),
        ];

        let routed = route(&mut events, &mut Keyboard::new(), context);

        assert_eq!(
            routed.actions,
            vec![
                AppAction::MoveHighlight(Navigation::Previous),
                AppAction::ToggleFilterMode,
                AppAction::Select,
            ]
        );
        assert!(events.is_empty());
    }

    #[test]
    fn a_lone_text_event_stays_while_the_filter_is_focused() {
        let mut events = vec![Event::Text("typed".to_owned())];
        let expected = events.clone();

        let routed = route(&mut events, &mut Keyboard::new(), KeyContext::default());

        assert!(routed.actions.is_empty());
        assert_eq!(events, expected);
    }

    #[test]
    fn shift_up_navigates_with_a_highlight_only() {
        let mut events = vec![press(EguiKey::ArrowUp, EguiModifiers::SHIFT)];

        let without_highlight = route(&mut events, &mut Keyboard::new(), KeyContext::default());
        assert!(without_highlight.actions.is_empty());
        assert!(events.is_empty());

        let mut events = vec![press(EguiKey::ArrowUp, EguiModifiers::SHIFT)];
        let with_highlight = route(
            &mut events,
            &mut Keyboard::new(),
            KeyContext {
                has_highlight: true,
            },
        );

        assert_eq!(
            with_highlight.actions,
            vec![AppAction::MoveHighlight(Navigation::Previous)]
        );
        assert!(events.is_empty());
    }

    #[test]
    fn paste_and_backspace_clear_the_label_selection() {
        let mut events = vec![Event::Paste("pasted".to_owned())];
        assert!(
            route(&mut events, &mut Keyboard::new(), KeyContext::default()).clear_label_selection
        );

        let mut events = vec![press(EguiKey::Backspace, EguiModifiers::NONE)];
        assert!(
            route(&mut events, &mut Keyboard::new(), KeyContext::default()).clear_label_selection
        );
    }

    #[test]
    fn copy_and_cut_keep_the_label_selection() {
        let mut events = vec![Event::Copy, Event::Cut];

        assert!(
            !route(&mut events, &mut Keyboard::new(), KeyContext::default()).clear_label_selection
        );
    }

    #[test]
    fn key_releases_and_window_focus_pass_through() {
        let mut events = vec![
            Event::Key {
                key: EguiKey::A,
                physical_key: None,
                pressed: false,
                repeat: false,
                modifiers: EguiModifiers::NONE,
            },
            Event::WindowFocused(false),
        ];
        let expected = events.clone();

        let routed = route(&mut events, &mut Keyboard::new(), KeyContext::default());

        assert!(routed.actions.is_empty());
        assert_eq!(events, expected);
    }
}
