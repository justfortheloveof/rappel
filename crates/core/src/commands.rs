//! Keyboard command classification, expressed without any GUI event type.

/// A key press reduced to the information policy needs to classify it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Key {
    Char(char),
    Enter,
    Escape,
    Tab,
    Up,
    Down,
    PageUp,
    PageDown,
    Function(u8),
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Modifiers {
    pub ctrl: bool,
    pub shift: bool,
    pub alt: bool,
}

/// A highlight move; clamping and page size are applied by navigation policy.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Navigation {
    Previous,
    Next,
    PageUp,
    PageDown,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum FocusDirection {
    Forward,
    Backward,
}

/// An action the app performs instead of editing the filter.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum AppAction {
    Select,
    Close,
    ToggleFilterMode,
    MoveHighlight(Navigation),
    CycleFocus(FocusDirection),
    CopySelection,
    CutSelection,
    Paste,
}

/// The three-way outcome of classifying a key.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum KeyCommand {
    Action(AppAction),
    FilterEdit,
    Ignored,
}

/// Classifies a key for the normal view while the filter has focus.
///
/// Stateful rules, such as gear focus and highlight availability, are applied
/// by callers on top of this plain mapping.
pub fn classify(key: Key, modifiers: Modifiers) -> KeyCommand {
    if let Some(action) = app_action(key, modifiers) {
        return KeyCommand::Action(action);
    }
    if is_ignored(key, modifiers) {
        return KeyCommand::Ignored;
    }
    KeyCommand::FilterEdit
}

fn app_action(key: Key, modifiers: Modifiers) -> Option<AppAction> {
    if modifiers == Modifiers::default() {
        return match key {
            Key::Enter => Some(AppAction::Select),
            Key::Escape => Some(AppAction::Close),
            Key::Tab => Some(AppAction::CycleFocus(FocusDirection::Forward)),
            Key::Up => Some(AppAction::MoveHighlight(Navigation::Previous)),
            Key::Down => Some(AppAction::MoveHighlight(Navigation::Next)),
            Key::PageUp => Some(AppAction::MoveHighlight(Navigation::PageUp)),
            Key::PageDown => Some(AppAction::MoveHighlight(Navigation::PageDown)),
            _ => None,
        };
    }

    if modifiers.shift && !modifiers.ctrl && !modifiers.alt && key == Key::Tab {
        return Some(AppAction::CycleFocus(FocusDirection::Backward));
    }

    if modifiers.ctrl && !modifiers.shift && !modifiers.alt {
        return match key {
            Key::Char('f') => Some(AppAction::ToggleFilterMode),
            Key::Char('c') => Some(AppAction::CopySelection),
            Key::Char('x') => Some(AppAction::CutSelection),
            Key::Char('v') => Some(AppAction::Paste),
            _ => None,
        };
    }

    None
}

fn is_ignored(key: Key, modifiers: Modifiers) -> bool {
    matches!(key, Key::Function(_))
        || (modifiers.ctrl && matches!(key, Key::Char('w' | 'n' | 's' | 'p')))
}
