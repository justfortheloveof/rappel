//! Keyboard command classification, expressed without any GUI event type.

use crate::settings::InterfaceScaleStep;

/// A key press reduced to the information policy needs to classify it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Key {
    /// A standalone modifier key press (Ctrl, Shift, Alt, Super/Meta),
    /// distinct from ordinary unhandled keys.
    Modifier,
    Char(char),
    Enter,
    Escape,
    Tab,
    Up,
    Down,
    PageUp,
    PageDown,
    Left,
    Right,
    Home,
    End,
    Backspace,
    Delete,
    Insert,
    Copy,
    Cut,
    Paste,
    /// Typed or IME text that arrives without a key press of its own.
    Text,
    Function(u8),
    /// A key with no closer match in this list.
    Other,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Modifiers {
    pub ctrl: bool,
    pub shift: bool,
    pub alt: bool,
    /// Meta/Command/Super is held as an extra modifier, not a Ctrl alias.
    pub meta: bool,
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
    OpenSettings,
    ReturnFocusToFilter,
    Zoom(InterfaceScaleStep),
}

/// The three-way outcome of classifying a key.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum KeyCommand {
    Action(AppAction),
    FilterEdit,
    Ignored,
}

/// The only two focusable controls in the normal view.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum Focus {
    #[default]
    Filter,
    Gear,
}

impl Focus {
    fn other(self) -> Self {
        match self {
            Self::Filter => Self::Gear,
            Self::Gear => Self::Filter,
        }
    }
}

/// State the key mapping cannot know on its own.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct KeyContext {
    /// Whether a result is highlighted.
    pub has_highlight: bool,
}

/// Owns keyboard focus and classifies keys against the current context.
pub struct Keyboard {
    focus: Focus,
}

impl Keyboard {
    pub fn new() -> Self {
        Self {
            focus: Focus::default(),
        }
    }

    pub fn focus(&self) -> Focus {
        self.focus
    }

    /// Returns focus to the filter, for example when settings close.
    /// The query and highlight belong to the Filter and are left untouched.
    pub fn focus_filter(&mut self) {
        self.focus = Focus::Filter;
    }

    /// Processes a key press, moving focus where the key demands it, and
    /// returns the command for the adapter to carry out.
    pub fn handle(&mut self, key: Key, modifiers: Modifiers, context: KeyContext) -> KeyCommand {
        match self.focus {
            Focus::Filter => self.handle_filter(key, modifiers, context),
            Focus::Gear => self.handle_gear(key, modifiers, context),
        }
    }

    fn toggle_focus(&mut self) {
        self.focus = self.focus.other();
    }

    fn handle_filter(&mut self, key: Key, modifiers: Modifiers, context: KeyContext) -> KeyCommand {
        let command = classify(key, modifiers);
        match command {
            KeyCommand::Action(AppAction::Select | AppAction::MoveHighlight(_))
                if !context.has_highlight =>
            {
                KeyCommand::Ignored
            }
            KeyCommand::Action(AppAction::CycleFocus(_)) => {
                self.toggle_focus();
                command
            }
            _ => command,
        }
    }

    fn handle_gear(&mut self, key: Key, modifiers: Modifiers, context: KeyContext) -> KeyCommand {
        if key == Key::Modifier {
            return KeyCommand::Ignored;
        }
        if let Some(step) = zoom_step(key, modifiers) {
            return KeyCommand::Action(AppAction::Zoom(step));
        }
        if key == Key::Tab && !modifiers.ctrl {
            self.toggle_focus();
            return KeyCommand::Action(AppAction::CycleFocus(focus_direction(modifiers.shift)));
        }
        let no_ctrl_or_alt = !modifiers.ctrl && !modifiers.alt;
        if no_ctrl_or_alt && matches!(key, Key::Enter | Key::Char(' ')) {
            return KeyCommand::Action(AppAction::OpenSettings);
        }
        if no_ctrl_or_alt && key == Key::Escape {
            self.focus = Focus::Filter;
            return KeyCommand::Action(AppAction::ReturnFocusToFilter);
        }
        self.focus = Focus::Filter;
        self.handle_filter(key, modifiers, context)
    }
}

impl Default for Keyboard {
    fn default() -> Self {
        Self::new()
    }
}

fn focus_direction(shift: bool) -> FocusDirection {
    if shift {
        FocusDirection::Backward
    } else {
        FocusDirection::Forward
    }
}

/// Plain key-to-intent mapping for the filter-focused normal view.
///
/// Focus and context rules are applied by `Keyboard`, never by an adapter.
fn classify(key: Key, modifiers: Modifiers) -> KeyCommand {
    if let Some(action) = app_action(key, modifiers) {
        return KeyCommand::Action(action);
    }
    if is_native_edit(key, modifiers) {
        return KeyCommand::FilterEdit;
    }
    KeyCommand::Ignored
}

/// Shift and Alt do not change the action keys; Ctrl reserves them for native
/// filter edits, except F and the exact zoom shortcuts.
fn app_action(key: Key, modifiers: Modifiers) -> Option<AppAction> {
    if !modifiers.ctrl {
        return match key {
            Key::Enter => Some(AppAction::Select),
            Key::Escape => Some(AppAction::Close),
            Key::Tab => Some(AppAction::CycleFocus(focus_direction(modifiers.shift))),
            Key::Up => Some(AppAction::MoveHighlight(Navigation::Previous)),
            Key::Down => Some(AppAction::MoveHighlight(Navigation::Next)),
            Key::PageUp => Some(AppAction::MoveHighlight(Navigation::PageUp)),
            Key::PageDown => Some(AppAction::MoveHighlight(Navigation::PageDown)),
            _ => None,
        };
    }

    if let Some(step) = zoom_step(key, modifiers) {
        return Some(AppAction::Zoom(step));
    }

    match key {
        Key::Char(c) if c.eq_ignore_ascii_case(&'f') => Some(AppAction::ToggleFilterMode),
        _ => None,
    }
}

/// Zoom shortcuts require Ctrl alone so modified variants stay inert.
fn zoom_step(key: Key, modifiers: Modifiers) -> Option<InterfaceScaleStep> {
    if !modifiers.ctrl || modifiers.shift || modifiers.alt || modifiers.meta {
        return None;
    }
    match key {
        Key::Char('=') => Some(InterfaceScaleStep::In),
        Key::Char('-') => Some(InterfaceScaleStep::Out),
        Key::Char('0') => Some(InterfaceScaleStep::Reset),
        _ => None,
    }
}

const CTRL_EDIT_LETTERS: &[char] = &['a', 'c', 'h', 'k', 'u', 'v', 'w', 'x', 'y', 'z'];
const CTRL_ALT_EDIT_LETTERS: &[char] = &['a', 'h', 'k', 'u', 'w', 'y'];

/// The filter's native editing gestures. Every combination not listed here is
/// inert rather than typed into the query.
fn is_native_edit(key: Key, modifiers: Modifiers) -> bool {
    if matches!(key, Key::Copy | Key::Cut | Key::Paste) {
        return true;
    }
    // Typed text arrives without a key press of its own, so no gesture can
    // carry a modifier into it.
    if key == Key::Text {
        return !modifiers.ctrl && !modifiers.alt && !modifiers.shift;
    }
    match (modifiers.ctrl, modifiers.alt, modifiers.shift) {
        (false, false, _) => matches!(
            key,
            Key::Char(_)
                | Key::Backspace
                | Key::Delete
                | Key::Home
                | Key::End
                | Key::Left
                | Key::Right
        ),
        (true, false, _) => {
            is_edit_letter(key, CTRL_EDIT_LETTERS)
                || matches!(
                    key,
                    Key::Backspace
                        | Key::Delete
                        | Key::Left
                        | Key::Right
                        | Key::Home
                        | Key::End
                        | Key::Up
                        | Key::Down
                )
        }
        (false, true, false) => {
            matches!(key, Key::Left | Key::Right | Key::Backspace | Key::Delete)
        }
        (false, true, true) => matches!(key, Key::Left | Key::Right),
        (true, true, false) => is_edit_letter(key, CTRL_ALT_EDIT_LETTERS),
        (true, true, true) => false,
    }
}

fn is_edit_letter(key: Key, letters: &[char]) -> bool {
    matches!(key, Key::Char(c) if letters.contains(&c.to_ascii_lowercase()))
}
