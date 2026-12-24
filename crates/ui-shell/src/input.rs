//! Translating egui events into core values.
//!
//! Core's classifier owns every keyboard decision on the normal screen; this
//! module maps the frame's events to its keys, applies the verdict to those
//! events and hands back the actions to carry out. Native filter edits stay in
//! the event list for egui's `TextEdit`.
//!
//! Keybind capture is the one egui-key translation that does not go through
//! core's classifier: the settings screen sits outside core's keyboard policy,
//! so a capture press is turned directly into a `Keybind` here.

use eframe::egui::{Event, ImeEvent, InputState, Key as EguiKey, Modifiers as EguiModifiers};
use rappel_core::{
    AppAction, InterfaceScaleStep, Key as CoreKey, KeyCommand, KeyContext, Keybind, KeybindKey,
    KeybindModifiers, Keyboard, Modifiers as CoreModifiers,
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
    input: &mut InputState,
    keyboard: &mut Keyboard,
    context: KeyContext,
) -> Routed {
    let super_held = super_key_down(input);
    let events = &mut input.events;
    let mut actions = Vec::new();
    let mut clear_label_selection = false;
    let mut index = 0;
    while index < events.len() {
        let Some(translated) = key_input(&events[index], super_held) else {
            index += 1;
            continue;
        };
        match keyboard.handle(translated.key, translated.modifiers, context) {
            KeyCommand::Action(action) => actions.push(action),
            KeyCommand::FilterEdit => {
                // Copy and Cut act on the query selection without invalidating
                // a label one; every other filter edit supersedes it.
                if !matches!(translated.key, CoreKey::Copy | CoreKey::Cut) {
                    clear_label_selection = true;
                }
                index += 1;
                continue;
            }
            KeyCommand::Ignored => {}
        }
        events.remove(index);
        discard_companion_text(events, index, translated.companion);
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

fn key_input(event: &Event, super_held: bool) -> Option<KeyInput> {
    match event {
        Event::Key {
            key,
            pressed: true,
            modifiers,
            ..
        } => Some(KeyInput {
            key: core_key(*key),
            modifiers: core_modifiers(*modifiers, super_held),
            companion: typed_char(*key),
        }),
        Event::Copy => Some(KeyInput::new(CoreKey::Copy)),
        Event::Cut => Some(KeyInput::new(CoreKey::Cut)),
        Event::Paste(_) => Some(KeyInput::new(CoreKey::Paste)),
        Event::Text(_) => Some(KeyInput::new(CoreKey::Text)),
        Event::Ime(ime) => match ime {
            ImeEvent::Preedit { text, .. } if !text.is_empty() => {
                Some(KeyInput::new(CoreKey::Text))
            }
            ImeEvent::Commit(text) if !text.is_empty() => Some(KeyInput::new(CoreKey::Text)),
            ImeEvent::DeleteSurrounding { .. } => Some(KeyInput::new(CoreKey::Text)),
            // Empty preedit and commit updates, and the deprecated
            // enabled/disabled notifications, carry no text to classify.
            _ => None,
        },
        _ => None,
    }
}

fn core_modifiers(modifiers: EguiModifiers, super_held: bool) -> CoreModifiers {
    CoreModifiers {
        ctrl: modifiers.ctrl || modifiers.command || modifiers.mac_cmd,
        shift: modifiers.shift,
        alt: modifiers.alt,
        meta: modifiers.mac_cmd || super_held,
    }
}

fn super_key_down(input: &InputState) -> bool {
    input.key_down(EguiKey::SuperLeft) || input.key_down(EguiKey::SuperRight)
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
        EguiKey::ShiftLeft
        | EguiKey::ShiftRight
        | EguiKey::ControlLeft
        | EguiKey::ControlRight
        | EguiKey::AltLeft
        | EguiKey::AltRight
        | EguiKey::SuperLeft
        | EguiKey::SuperRight => CoreKey::Modifier,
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

/// Takes the first exact Ctrl-only zoom key press and its companion text.
/// Modified variants, extra held modifiers and unrelated events stay in the
/// frame untouched.
pub(crate) fn take_zoom_shortcut(input: &mut InputState) -> Option<InterfaceScaleStep> {
    if super_key_down(input) {
        return None;
    }
    let mut index = 0;
    while index < input.events.len() {
        let key = match &input.events[index] {
            Event::Key {
                key,
                pressed: true,
                modifiers,
                ..
            } if !modifiers.mac_cmd && modifiers.matches_exact(EguiModifiers::CTRL) => *key,
            _ => {
                index += 1;
                continue;
            }
        };
        let Some(shortcut) = zoom_shortcut(key) else {
            index += 1;
            continue;
        };
        let companion = typed_char(key);
        input.events.remove(index);
        discard_companion_text(&mut input.events, index, companion);
        return Some(shortcut);
    }
    None
}

fn zoom_shortcut(key: EguiKey) -> Option<InterfaceScaleStep> {
    match key {
        EguiKey::Equals => Some(InterfaceScaleStep::In),
        EguiKey::Minus => Some(InterfaceScaleStep::Out),
        EguiKey::Num0 => Some(InterfaceScaleStep::Reset),
        _ => None,
    }
}

// This file has two jobs: frame routing goes through core's classifier, while
// keybind capture reads the physical press directly because the settings screen
// sits outside core's keyboard policy.

/// A key press while capturing, reduced to the combo or a cancellation.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum CaptureOutcome {
    None,
    Cancelled,
    Captured(Keybind),
}

pub(crate) fn take_capture_key(input: &mut InputState) -> CaptureOutcome {
    // Read before the retain: the closure must not borrow `input` twice.
    let win = super_key_down(input);
    let mut outcome = CaptureOutcome::None;
    input.events.retain(|event| match event {
        Event::Key {
            key,
            physical_key,
            pressed: true,
            modifiers,
            ..
        } => {
            let keybind =
                (*physical_key).and_then(|physical| keybind_from(physical, *modifiers, win));
            if *key == EguiKey::Escape {
                outcome = CaptureOutcome::Cancelled;
            } else if let Some(keybind) = keybind {
                outcome = CaptureOutcome::Captured(keybind);
            }
            false
        }
        Event::Text(_) => false,
        _ => true,
    });
    outcome
}

/// The keybind for a physical key press, or `None` for a key that cannot be
/// bound; the event stays consumed either way.
fn keybind_from(physical: EguiKey, modifiers: EguiModifiers, win: bool) -> Option<Keybind> {
    let key = match physical {
        EguiKey::ArrowUp => KeybindKey::ArrowUp,
        EguiKey::ArrowDown => KeybindKey::ArrowDown,
        EguiKey::ArrowLeft => KeybindKey::ArrowLeft,
        EguiKey::ArrowRight => KeybindKey::ArrowRight,
        EguiKey::Tab => KeybindKey::Tab,
        EguiKey::Backspace => KeybindKey::Backspace,
        EguiKey::Enter => KeybindKey::Enter,
        EguiKey::Space => KeybindKey::Space,
        EguiKey::Insert => KeybindKey::Insert,
        EguiKey::Delete => KeybindKey::Delete,
        EguiKey::Home => KeybindKey::Home,
        EguiKey::End => KeybindKey::End,
        EguiKey::PageUp => KeybindKey::PageUp,
        EguiKey::PageDown => KeybindKey::PageDown,
        EguiKey::Comma => KeybindKey::Comma,
        EguiKey::Backslash => KeybindKey::Backslash,
        EguiKey::Slash => KeybindKey::Slash,
        EguiKey::OpenBracket => KeybindKey::BracketLeft,
        EguiKey::CloseBracket => KeybindKey::BracketRight,
        EguiKey::Backtick => KeybindKey::Backquote,
        EguiKey::Minus => KeybindKey::Minus,
        EguiKey::Period => KeybindKey::Period,
        EguiKey::Plus => KeybindKey::NumpadAdd,
        EguiKey::Equals => KeybindKey::Equal,
        EguiKey::Semicolon => KeybindKey::Semicolon,
        EguiKey::Quote => KeybindKey::Quote,
        EguiKey::Num0 => KeybindKey::Digit0,
        EguiKey::Num1 => KeybindKey::Digit1,
        EguiKey::Num2 => KeybindKey::Digit2,
        EguiKey::Num3 => KeybindKey::Digit3,
        EguiKey::Num4 => KeybindKey::Digit4,
        EguiKey::Num5 => KeybindKey::Digit5,
        EguiKey::Num6 => KeybindKey::Digit6,
        EguiKey::Num7 => KeybindKey::Digit7,
        EguiKey::Num8 => KeybindKey::Digit8,
        EguiKey::Num9 => KeybindKey::Digit9,
        EguiKey::A => KeybindKey::KeyA,
        EguiKey::B => KeybindKey::KeyB,
        EguiKey::C => KeybindKey::KeyC,
        EguiKey::D => KeybindKey::KeyD,
        EguiKey::E => KeybindKey::KeyE,
        EguiKey::F => KeybindKey::KeyF,
        EguiKey::G => KeybindKey::KeyG,
        EguiKey::H => KeybindKey::KeyH,
        EguiKey::I => KeybindKey::KeyI,
        EguiKey::J => KeybindKey::KeyJ,
        EguiKey::K => KeybindKey::KeyK,
        EguiKey::L => KeybindKey::KeyL,
        EguiKey::M => KeybindKey::KeyM,
        EguiKey::N => KeybindKey::KeyN,
        EguiKey::O => KeybindKey::KeyO,
        EguiKey::P => KeybindKey::KeyP,
        EguiKey::Q => KeybindKey::KeyQ,
        EguiKey::R => KeybindKey::KeyR,
        EguiKey::S => KeybindKey::KeyS,
        EguiKey::T => KeybindKey::KeyT,
        EguiKey::U => KeybindKey::KeyU,
        EguiKey::V => KeybindKey::KeyV,
        EguiKey::W => KeybindKey::KeyW,
        EguiKey::X => KeybindKey::KeyX,
        EguiKey::Y => KeybindKey::KeyY,
        EguiKey::Z => KeybindKey::KeyZ,
        EguiKey::F1 => KeybindKey::F1,
        EguiKey::F2 => KeybindKey::F2,
        EguiKey::F3 => KeybindKey::F3,
        EguiKey::F4 => KeybindKey::F4,
        EguiKey::F5 => KeybindKey::F5,
        EguiKey::F6 => KeybindKey::F6,
        EguiKey::F7 => KeybindKey::F7,
        EguiKey::F8 => KeybindKey::F8,
        EguiKey::F9 => KeybindKey::F9,
        EguiKey::F10 => KeybindKey::F10,
        EguiKey::F11 => KeybindKey::F11,
        EguiKey::F12 => KeybindKey::F12,
        EguiKey::F13 => KeybindKey::F13,
        EguiKey::F14 => KeybindKey::F14,
        EguiKey::F15 => KeybindKey::F15,
        EguiKey::F16 => KeybindKey::F16,
        EguiKey::F17 => KeybindKey::F17,
        EguiKey::F18 => KeybindKey::F18,
        EguiKey::F19 => KeybindKey::F19,
        EguiKey::F20 => KeybindKey::F20,
        EguiKey::F21 => KeybindKey::F21,
        EguiKey::F22 => KeybindKey::F22,
        EguiKey::F23 => KeybindKey::F23,
        EguiKey::F24 => KeybindKey::F24,
        EguiKey::BrowserBack => KeybindKey::BrowserBack,
        EguiKey::BrowserForward => KeybindKey::BrowserForward,
        EguiKey::BrowserRefresh => KeybindKey::BrowserRefresh,
        EguiKey::BrowserSearch => KeybindKey::BrowserSearch,
        EguiKey::BrowserHome => KeybindKey::BrowserHome,
        EguiKey::BrowserFavorites => KeybindKey::BrowserFavorites,
        EguiKey::BrowserStop => KeybindKey::BrowserStop,
        EguiKey::MediaPlayPause => KeybindKey::MediaPlayPause,
        EguiKey::MediaTrackNext => KeybindKey::MediaTrackNext,
        EguiKey::MediaTrackPrevious => KeybindKey::MediaTrackPrevious,
        EguiKey::MediaStop => KeybindKey::MediaStop,
        EguiKey::AudioVolumeMute => KeybindKey::AudioVolumeMute,
        EguiKey::AudioVolumeDown => KeybindKey::AudioVolumeDown,
        EguiKey::AudioVolumeUp => KeybindKey::AudioVolumeUp,
        EguiKey::LaunchMail => KeybindKey::LaunchMail,
        EguiKey::LaunchApp1 => KeybindKey::LaunchApp1,
        EguiKey::LaunchApp2 => KeybindKey::LaunchApp2,
        EguiKey::IntlBackslash => KeybindKey::IntlBackslash,
        EguiKey::CapsLock => KeybindKey::CapsLock,
        EguiKey::NumLock => KeybindKey::NumLock,
        EguiKey::ScrollLock => KeybindKey::ScrollLock,
        EguiKey::PrintScreen => KeybindKey::PrintScreen,
        EguiKey::Pause => KeybindKey::Pause,
        EguiKey::Menu => KeybindKey::ContextMenu,
        EguiKey::Help => KeybindKey::Help,
        EguiKey::Sleep => KeybindKey::Sleep,
        EguiKey::Escape
        | EguiKey::Copy
        | EguiKey::Cut
        | EguiKey::Paste
        | EguiKey::Colon
        | EguiKey::Pipe
        | EguiKey::Questionmark
        | EguiKey::Exclamationmark
        | EguiKey::OpenCurlyBracket
        | EguiKey::CloseCurlyBracket
        | EguiKey::F25
        | EguiKey::F26
        | EguiKey::F27
        | EguiKey::F28
        | EguiKey::F29
        | EguiKey::F30
        | EguiKey::F31
        | EguiKey::F32
        | EguiKey::F33
        | EguiKey::F34
        | EguiKey::F35
        | EguiKey::Fn
        | EguiKey::Eject
        | EguiKey::Power
        | EguiKey::Clear
        | EguiKey::ShiftLeft
        | EguiKey::ShiftRight
        | EguiKey::ControlLeft
        | EguiKey::ControlRight
        | EguiKey::AltLeft
        | EguiKey::AltRight
        | EguiKey::SuperLeft
        | EguiKey::SuperRight => return None,
    };
    Some(Keybind::new(
        KeybindModifiers {
            ctrl: modifiers.ctrl,
            alt: modifiers.alt,
            shift: modifiers.shift,
            win,
        },
        key,
    ))
}

#[cfg(test)]
mod tests {
    use eframe::egui::{
        Event, ImeEvent, InputState, Key as EguiKey, Modifiers as EguiModifiers, pos2,
    };
    use rappel_core::{
        AppAction, Focus, InterfaceScaleStep, KeyContext, Keybind, KeybindKey, KeybindModifiers,
        Keyboard, Modifiers, Navigation,
    };

    use super::{CaptureOutcome, keybind_from, route, take_capture_key, take_zoom_shortcut};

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
        let mut input = InputState::default();
        input.events = vec![
            press(EguiKey::A, EguiModifiers::ALT),
            Event::Text("a".to_owned()),
        ];

        let routed = route(&mut input, &mut Keyboard::new(), KeyContext::default());

        assert!(routed.actions.is_empty());
        assert!(input.events.is_empty());
    }

    #[test]
    fn filter_edits_stay_for_the_widget() {
        let mut input = InputState::default();
        input.events = vec![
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
        let expected = input.events.clone();

        let routed = route(&mut input, &mut Keyboard::new(), KeyContext::default());

        assert!(routed.actions.is_empty());
        assert_eq!(input.events, expected);
    }

    #[test]
    fn gear_focus_types_text_ime_and_clipboard_events_through_to_filter() {
        for (event, clears_selection) in [
            (Event::Text("typed".to_owned()), true),
            (
                Event::Ime(ImeEvent::Preedit {
                    text: "preedit".to_owned(),
                    active_range_chars: None,
                }),
                true,
            ),
            (Event::Ime(ImeEvent::Commit("composition".to_owned())), true),
            (
                Event::Ime(ImeEvent::DeleteSurrounding {
                    before_chars: 1,
                    after_chars: 1,
                }),
                true,
            ),
            (Event::Copy, false),
            (Event::Cut, false),
            (Event::Paste("pasted".to_owned()), true),
        ] {
            let mut input = InputState::default();
            input.events = vec![event.clone()];
            let expected = input.events.clone();
            let mut keyboard = gear_focused();

            let routed = route(&mut input, &mut keyboard, KeyContext::default());

            assert!(routed.actions.is_empty(), "{event:?} produced an action");
            assert_eq!(
                keyboard.focus(),
                Focus::Filter,
                "{event:?} did not move focus to the filter"
            );
            assert_eq!(input.events, expected, "{event:?} was not kept");
            assert_eq!(
                routed.clear_label_selection, clears_selection,
                "{event:?} cleared a label selection incorrectly"
            );
        }
    }

    #[allow(deprecated)]
    fn textless_ime_events() -> Vec<Event> {
        vec![
            Event::Ime(ImeEvent::Preedit {
                text: String::new(),
                active_range_chars: None,
            }),
            Event::Ime(ImeEvent::Commit(String::new())),
            Event::Ime(ImeEvent::Enabled),
            Event::Ime(ImeEvent::Disabled),
        ]
    }

    #[test]
    fn textless_ime_events_leave_focus_events_and_selection_alone() {
        for (mut keyboard, focus) in [
            (gear_focused(), Focus::Gear),
            (Keyboard::new(), Focus::Filter),
        ] {
            for event in textless_ime_events() {
                let mut input = InputState::default();
                input.events = vec![event.clone()];
                let expected = input.events.clone();

                let routed = route(&mut input, &mut keyboard, KeyContext::default());

                assert!(routed.actions.is_empty(), "{event:?} produced an action");
                assert_eq!(
                    keyboard.focus(),
                    focus,
                    "{event:?} moved focus off {focus:?}"
                );
                assert!(
                    !routed.clear_label_selection,
                    "{event:?} cleared a label selection"
                );
                assert_eq!(
                    input.events, expected,
                    "{event:?} was not left for the widget"
                );
            }
        }
    }

    #[test]
    fn standalone_modifiers_on_gear_stay_on_gear_and_are_removed() {
        for key in [
            EguiKey::ShiftLeft,
            EguiKey::ShiftRight,
            EguiKey::ControlLeft,
            EguiKey::ControlRight,
            EguiKey::AltLeft,
            EguiKey::AltRight,
            EguiKey::SuperLeft,
            EguiKey::SuperRight,
        ] {
            let mut input = InputState::default();
            input.events = vec![press(key, EguiModifiers::NONE)];
            let mut keyboard = gear_focused();

            let routed = route(&mut input, &mut keyboard, KeyContext::default());

            assert!(routed.actions.is_empty(), "{key:?} produced an action");
            assert_eq!(
                keyboard.focus(),
                Focus::Gear,
                "{key:?} moved focus off the gear"
            );
            assert!(input.events.is_empty(), "{key:?} was not removed");
        }
    }

    #[test]
    fn space_on_gear_opens_settings_and_discards_companion_text() {
        let mut input = InputState::default();
        input.events = vec![
            press(EguiKey::Space, EguiModifiers::NONE),
            Event::Text(" ".to_owned()),
        ];
        let mut keyboard = gear_focused();

        let routed = route(&mut input, &mut keyboard, KeyContext::default());

        assert_eq!(routed.actions, vec![AppAction::OpenSettings]);
        assert_eq!(keyboard.focus(), Focus::Gear);
        assert!(input.events.is_empty());
    }

    #[test]
    fn printable_character_on_gear_moves_focus_and_keeps_key_and_text() {
        let mut input = InputState::default();
        input.events = vec![
            press(EguiKey::A, EguiModifiers::NONE),
            Event::Text("a".to_owned()),
        ];
        let expected = input.events.clone();
        let mut keyboard = gear_focused();

        let routed = route(&mut input, &mut keyboard, KeyContext::default());

        assert!(routed.actions.is_empty());
        assert_eq!(keyboard.focus(), Focus::Filter);
        assert_eq!(input.events, expected);
        assert!(routed.clear_label_selection);
    }

    #[test]
    fn rejected_modified_combos_on_gear_match_filter_routing() {
        for (key, modifiers, companion) in [
            (
                EguiKey::Equals,
                EguiModifiers::CTRL | EguiModifiers::SHIFT,
                Some("="),
            ),
            (EguiKey::F, EguiModifiers::CTRL, Some("f")),
            (EguiKey::Enter, EguiModifiers::CTRL, None),
            (EguiKey::Space, EguiModifiers::CTRL, Some(" ")),
            (EguiKey::Escape, EguiModifiers::CTRL, None),
            (EguiKey::Enter, EguiModifiers::ALT, None),
        ] {
            let mut events = vec![press(key, modifiers)];
            if let Some(text) = companion {
                events.push(Event::Text(text.to_owned()));
            }

            let mut gear_input = InputState::default();
            gear_input.events = events.clone();
            let mut gear = gear_focused();
            let gear_routed = route(&mut gear_input, &mut gear, KeyContext::default());

            let mut filter_input = InputState::default();
            filter_input.events = events;
            let filter_routed = route(
                &mut filter_input,
                &mut Keyboard::new(),
                KeyContext::default(),
            );

            assert_eq!(
                gear.focus(),
                Focus::Filter,
                "{key:?} {modifiers:?} did not move focus to the filter"
            );
            assert_eq!(
                gear_routed.actions, filter_routed.actions,
                "{key:?} {modifiers:?} actions differed from filter routing"
            );
            assert_eq!(
                gear_input.events, filter_input.events,
                "{key:?} {modifiers:?} event retention differed from filter routing"
            );
            assert_eq!(
                gear_routed.clear_label_selection, filter_routed.clear_label_selection,
                "{key:?} {modifiers:?} selection clearing differed from filter routing"
            );
            assert!(
                !gear_routed
                    .actions
                    .iter()
                    .any(|action| matches!(action, AppAction::Zoom(_))),
                "{key:?} {modifiers:?} zoomed"
            );
        }
    }

    #[test]
    fn ctrl_f_on_gear_toggles_filter_mode_and_discards_companion_text() {
        let mut input = InputState::default();
        input.events = vec![
            press(EguiKey::F, EguiModifiers::CTRL),
            Event::Text("f".to_owned()),
        ];
        let mut keyboard = gear_focused();

        let routed = route(&mut input, &mut keyboard, KeyContext::default());

        assert_eq!(routed.actions, vec![AppAction::ToggleFilterMode]);
        assert_eq!(keyboard.focus(), Focus::Filter);
        assert!(input.events.is_empty());
    }

    #[test]
    fn gear_focus_zoom_shortcuts_keep_focus_and_discard_companion_text() {
        for (key, text, expected) in [
            (EguiKey::Equals, "=", InterfaceScaleStep::In),
            (EguiKey::Minus, "-", InterfaceScaleStep::Out),
            (EguiKey::Num0, "0", InterfaceScaleStep::Reset),
        ] {
            let mut input = InputState::default();
            input.events = vec![
                press(key, EguiModifiers::CTRL),
                Event::Text(text.to_owned()),
            ];
            let mut keyboard = gear_focused();

            let routed = route(&mut input, &mut keyboard, KeyContext::default());

            assert_eq!(
                routed.actions,
                vec![AppAction::Zoom(expected)],
                "{key:?} did not zoom"
            );
            assert_eq!(keyboard.focus(), Focus::Gear);
            assert!(input.events.is_empty(), "{key:?} left events behind");
        }
    }

    #[test]
    fn action_keys_are_removed_and_returned_in_order() {
        let context = KeyContext {
            has_highlight: true,
        };
        let mut input = InputState::default();
        input.events = vec![
            press(EguiKey::ArrowUp, EguiModifiers::NONE),
            press(EguiKey::F, EguiModifiers::CTRL),
            Event::Text("f".to_owned()),
            press(EguiKey::Enter, EguiModifiers::NONE),
        ];

        let routed = route(&mut input, &mut Keyboard::new(), context);

        assert_eq!(
            routed.actions,
            vec![
                AppAction::MoveHighlight(Navigation::Previous),
                AppAction::ToggleFilterMode,
                AppAction::Select,
            ]
        );
        assert!(input.events.is_empty());
    }

    #[test]
    fn a_lone_text_event_stays_while_the_filter_is_focused() {
        let mut input = InputState::default();
        input.events = vec![Event::Text("typed".to_owned())];
        let expected = input.events.clone();

        let routed = route(&mut input, &mut Keyboard::new(), KeyContext::default());

        assert!(routed.actions.is_empty());
        assert_eq!(input.events, expected);
    }

    #[test]
    fn shift_up_navigates_with_a_highlight_only() {
        let mut input = InputState::default();
        input.events = vec![press(EguiKey::ArrowUp, EguiModifiers::SHIFT)];

        let without_highlight = route(&mut input, &mut Keyboard::new(), KeyContext::default());
        assert!(without_highlight.actions.is_empty());
        assert!(input.events.is_empty());

        let mut input = InputState::default();
        input.events = vec![press(EguiKey::ArrowUp, EguiModifiers::SHIFT)];
        let with_highlight = route(
            &mut input,
            &mut Keyboard::new(),
            KeyContext {
                has_highlight: true,
            },
        );

        assert_eq!(
            with_highlight.actions,
            vec![AppAction::MoveHighlight(Navigation::Previous)]
        );
        assert!(input.events.is_empty());
    }

    #[test]
    fn paste_and_backspace_clear_the_label_selection() {
        let mut input = InputState::default();
        input.events = vec![Event::Paste("pasted".to_owned())];
        assert!(
            route(&mut input, &mut Keyboard::new(), KeyContext::default()).clear_label_selection
        );

        let mut input = InputState::default();
        input.events = vec![press(EguiKey::Backspace, EguiModifiers::NONE)];
        assert!(
            route(&mut input, &mut Keyboard::new(), KeyContext::default()).clear_label_selection
        );
    }

    #[test]
    fn copy_and_cut_keep_the_label_selection() {
        let mut input = InputState::default();
        input.events = vec![Event::Copy, Event::Cut];

        assert!(
            !route(&mut input, &mut Keyboard::new(), KeyContext::default()).clear_label_selection
        );
    }

    #[test]
    fn mac_command_zoom_is_discarded_without_an_action() {
        for modifiers in [
            EguiModifiers::CTRL | EguiModifiers::MAC_CMD,
            EguiModifiers::MAC_CMD,
        ] {
            let mut input = InputState::default();
            input.events.push(press(EguiKey::Equals, modifiers));
            input.events.push(Event::Text("=".to_owned()));

            let routed = route(&mut input, &mut Keyboard::new(), KeyContext::default());

            assert!(
                routed.actions.is_empty(),
                "{modifiers:?} produced an action"
            );
            assert!(
                input.events.is_empty(),
                "{modifiers:?} was not discarded with its companion"
            );
        }
    }

    #[test]
    fn held_super_prevents_normal_screen_zoom() {
        for key in [EguiKey::SuperLeft, EguiKey::SuperRight] {
            let mut input = InputState::default();
            input.keys_down.insert(key);
            input
                .events
                .push(press(EguiKey::Equals, EguiModifiers::CTRL));
            input.events.push(Event::Text("=".to_owned()));

            let routed = route(&mut input, &mut Keyboard::new(), KeyContext::default());

            assert!(routed.actions.is_empty(), "{key:?} still zoomed");
            assert!(
                input.events.is_empty(),
                "{key:?} was not discarded with its companion"
            );
        }
    }

    #[test]
    fn ctrl_command_without_mac_cmd_still_routes_normal_screen_zoom() {
        let mut input = InputState::default();
        input.events.push(press(
            EguiKey::Equals,
            EguiModifiers::CTRL | EguiModifiers::COMMAND,
        ));
        input.events.push(Event::Text("=".to_owned()));

        let routed = route(&mut input, &mut Keyboard::new(), KeyContext::default());

        assert_eq!(
            routed.actions,
            vec![AppAction::Zoom(InterfaceScaleStep::In)]
        );
        assert!(input.events.is_empty());
    }

    #[test]
    fn exact_ctrl_zoom_combos_are_taken_with_their_companion_text() {
        for (key, text, expected) in [
            (EguiKey::Equals, "=", InterfaceScaleStep::In),
            (EguiKey::Minus, "-", InterfaceScaleStep::Out),
            (EguiKey::Num0, "0", InterfaceScaleStep::Reset),
        ] {
            let mut input = InputState::default();
            input.events.push(Event::PointerMoved(pos2(1.0, 2.0)));
            input.events.push(press(key, EguiModifiers::CTRL));
            input.events.push(Event::Text(text.to_owned()));
            input.events.push(Event::PointerMoved(pos2(3.0, 4.0)));

            assert_eq!(
                take_zoom_shortcut(&mut input),
                Some(expected),
                "{key:?} was not a zoom shortcut"
            );
            assert_eq!(
                input.events,
                vec![
                    Event::PointerMoved(pos2(1.0, 2.0)),
                    Event::PointerMoved(pos2(3.0, 4.0)),
                ],
                "{key:?} did not consume only its own key and companion text"
            );
        }
    }

    #[test]
    fn ctrl_command_is_accepted_but_mac_command_alone_is_not() {
        let mut input = InputState::default();
        input.events.push(press(
            EguiKey::Equals,
            EguiModifiers::CTRL | EguiModifiers::COMMAND,
        ));
        assert_eq!(take_zoom_shortcut(&mut input), Some(InterfaceScaleStep::In));
        assert!(input.events.is_empty());

        let mut input = InputState::default();
        input
            .events
            .push(press(EguiKey::Equals, EguiModifiers::COMMAND));
        let expected = input.events.clone();
        assert_eq!(take_zoom_shortcut(&mut input), None);
        assert_eq!(input.events, expected);
    }

    #[test]
    fn extra_command_or_super_modifiers_prevent_zoom() {
        let mut input = InputState::default();
        input.events.push(press(
            EguiKey::Equals,
            EguiModifiers::CTRL | EguiModifiers::MAC_CMD,
        ));
        let expected = input.events.clone();
        assert_eq!(take_zoom_shortcut(&mut input), None);
        assert_eq!(input.events, expected);

        let mut input = InputState::default();
        input.keys_down.insert(EguiKey::SuperLeft);
        input
            .events
            .push(press(EguiKey::Equals, EguiModifiers::CTRL));
        let expected = input.events.clone();
        assert_eq!(take_zoom_shortcut(&mut input), None);
        assert_eq!(input.events, expected);
    }

    #[test]
    fn modified_or_non_ctrl_zoom_combos_stay_unconsumed() {
        let rejected = [
            (EguiKey::Equals, EguiModifiers::CTRL | EguiModifiers::SHIFT),
            (EguiKey::Plus, EguiModifiers::CTRL),
            (EguiKey::Plus, EguiModifiers::CTRL | EguiModifiers::SHIFT),
            (EguiKey::Minus, EguiModifiers::CTRL | EguiModifiers::SHIFT),
            (EguiKey::Equals, EguiModifiers::CTRL | EguiModifiers::ALT),
            (EguiKey::Num0, EguiModifiers::CTRL | EguiModifiers::ALT),
            (EguiKey::Equals, EguiModifiers::NONE),
        ];
        for (key, modifiers) in rejected {
            let mut input = InputState::default();
            input.events.push(press(key, modifiers));
            input.events.push(Event::Text("=".to_owned()));
            let expected = input.events.clone();

            assert_eq!(
                take_zoom_shortcut(&mut input),
                None,
                "{key:?} with {modifiers:?} zoomed"
            );
            assert_eq!(
                input.events, expected,
                "{key:?} with {modifiers:?} was consumed"
            );
        }

        let mut input = InputState::default();
        input.events.push(Event::Key {
            key: EguiKey::Equals,
            physical_key: None,
            pressed: false,
            repeat: false,
            modifiers: EguiModifiers::CTRL,
        });
        let expected = input.events.clone();
        assert_eq!(take_zoom_shortcut(&mut input), None);
        assert_eq!(input.events, expected);
    }

    #[test]
    fn key_releases_and_window_focus_pass_through() {
        let mut input = InputState::default();
        input.events = vec![
            Event::Key {
                key: EguiKey::A,
                physical_key: None,
                pressed: false,
                repeat: false,
                modifiers: EguiModifiers::NONE,
            },
            Event::WindowFocused(false),
        ];
        let expected = input.events.clone();

        let routed = route(&mut input, &mut Keyboard::new(), KeyContext::default());

        assert!(routed.actions.is_empty());
        assert_eq!(input.events, expected);
    }

    // Keybind capture: a press reads the physical key straight into a `Keybind`.
    fn key_event(key: EguiKey, modifiers: EguiModifiers) -> Event {
        Event::Key {
            key,
            physical_key: Some(key),
            pressed: true,
            repeat: false,
            modifiers,
        }
    }

    fn ctrl_k() -> Keybind {
        Keybind::new(
            KeybindModifiers {
                ctrl: true,
                ..KeybindModifiers::default()
            },
            KeybindKey::KeyK,
        )
    }

    #[test]
    fn a_backtick_with_alt_becomes_the_backquote_keybind_text() {
        let modifiers = EguiModifiers {
            alt: true,
            ..EguiModifiers::NONE
        };
        let keybind = keybind_from(EguiKey::Backtick, modifiers, false).expect("alt+backtick");
        assert_eq!(keybind.to_string(), "alt+backquote");
    }

    #[test]
    fn a_letter_keeps_its_modifiers_in_a_stable_order() {
        let modifiers = EguiModifiers {
            ctrl: true,
            shift: true,
            ..EguiModifiers::NONE
        };
        assert_eq!(
            keybind_from(EguiKey::K, modifiers, false),
            Some(Keybind::new(
                KeybindModifiers {
                    ctrl: true,
                    shift: true,
                    ..KeybindModifiers::default()
                },
                KeybindKey::KeyK
            ))
        );
    }

    #[test]
    fn modifier_keys_alone_do_not_finish_capture() {
        assert_eq!(
            keybind_from(EguiKey::AltLeft, EguiModifiers::NONE, false),
            None
        );
        assert_eq!(
            keybind_from(EguiKey::ShiftRight, EguiModifiers::NONE, false),
            None
        );
        assert_eq!(
            keybind_from(EguiKey::SuperLeft, EguiModifiers::NONE, false),
            None
        );
        assert_eq!(
            keybind_from(EguiKey::Escape, EguiModifiers::NONE, false),
            None
        );
    }

    #[test]
    fn a_captured_key_drops_its_companion_text_but_not_pointer_events() {
        let mut input = InputState::default();
        input.events.push(Event::Text("k".to_owned()));
        input.events.push(Event::PointerMoved(pos2(1.0, 2.0)));
        input.events.push(key_event(
            EguiKey::K,
            EguiModifiers {
                ctrl: true,
                ..EguiModifiers::NONE
            },
        ));
        assert_eq!(
            take_capture_key(&mut input),
            CaptureOutcome::Captured(ctrl_k())
        );
        assert_eq!(input.events, vec![Event::PointerMoved(pos2(1.0, 2.0))]);
    }

    #[test]
    fn escape_cancels_capture() {
        let mut input = InputState::default();
        input
            .events
            .push(key_event(EguiKey::Escape, EguiModifiers::NONE));
        assert_eq!(take_capture_key(&mut input), CaptureOutcome::Cancelled);
        assert!(input.events.is_empty());
    }

    #[test]
    fn capture_uses_the_physical_key() {
        let shift = EguiModifiers {
            shift: true,
            ..EguiModifiers::NONE
        };
        let mut input = InputState::default();
        input.events.push(Event::Key {
            key: EguiKey::OpenCurlyBracket,
            physical_key: Some(EguiKey::OpenBracket),
            pressed: true,
            repeat: false,
            modifiers: shift,
        });
        assert_eq!(
            take_capture_key(&mut input),
            CaptureOutcome::Captured(Keybind::new(
                KeybindModifiers {
                    shift: true,
                    ..KeybindModifiers::default()
                },
                KeybindKey::BracketLeft
            ))
        );

        let mut input = InputState::default();
        input.events.push(Event::Key {
            key: EguiKey::Exclamationmark,
            physical_key: Some(EguiKey::Num1),
            pressed: true,
            repeat: false,
            modifiers: shift,
        });
        assert_eq!(
            take_capture_key(&mut input),
            CaptureOutcome::Captured(Keybind::new(
                KeybindModifiers {
                    shift: true,
                    ..KeybindModifiers::default()
                },
                KeybindKey::Digit1
            ))
        );
    }

    #[test]
    fn a_press_outside_the_keybind_set_keeps_listening() {
        for key in [EguiKey::F25, EguiKey::Fn, EguiKey::Power, EguiKey::Copy] {
            let mut input = InputState::default();
            input.events.push(key_event(key, EguiModifiers::NONE));
            assert_eq!(
                take_capture_key(&mut input),
                CaptureOutcome::None,
                "{key:?} was captured"
            );
            assert!(input.events.is_empty(), "{key:?} was not consumed");
        }

        let mut input = InputState::default();
        input.events.push(Event::Key {
            key: EguiKey::A,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: EguiModifiers::NONE,
        });
        assert_eq!(take_capture_key(&mut input), CaptureOutcome::None);
        assert!(
            input.events.is_empty(),
            "a press without a physical key was not consumed"
        );
    }

    #[test]
    fn a_held_win_key_is_recorded() {
        let mut input = InputState::default();
        input.keys_down.insert(EguiKey::SuperLeft);
        input
            .events
            .push(key_event(EguiKey::K, EguiModifiers::NONE));
        assert_eq!(
            take_capture_key(&mut input),
            CaptureOutcome::Captured(Keybind::new(
                KeybindModifiers {
                    win: true,
                    ..KeybindModifiers::default()
                },
                KeybindKey::KeyK
            ))
        );
    }

    #[test]
    fn every_keybind_key_is_capturable() {
        for expected in KeybindKey::ALL {
            let found = EguiKey::ALL.iter().find(|&physical| {
                keybind_from(*physical, EguiModifiers::NONE, false)
                    == Some(Keybind::new(KeybindModifiers::default(), expected))
            });
            assert!(found.is_some(), "no egui key captures {expected:?}");
        }
    }
}
