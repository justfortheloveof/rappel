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
    Left,
    Right,
    Home,
    End,
    Delete,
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

/// How an action's clipboard write must be handled at the OS boundary.
///
/// The echo guard itself belongs to the adapter; this is only the core's
/// policy for which kind of write the adapter performs.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ClipboardWrite {
    /// A Selection: consume the one-shot self-write echo guard and promote.
    Guarded,
    /// A copied or cut text value: normal Capture, leaving the guard intact.
    Capturable,
}

/// An action the app performs instead of editing the filter.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum AppAction {
    Select,
    Close,
    ToggleFilterMode,
    MoveHighlight(Navigation),
    CycleFocus(FocusDirection),
    CopyText,
    CutText,
    Paste,
    OpenSettings,
    ReturnFocusToFilter,
}

impl AppAction {
    /// The clipboard write this action requires, if it writes at all.
    pub const fn clipboard_write_kind(self) -> Option<ClipboardWrite> {
        match self {
            Self::Select => Some(ClipboardWrite::Guarded),
            Self::CopyText | Self::CutText => Some(ClipboardWrite::Capturable),
            _ => None,
        }
    }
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
    /// UTF-8 bytes in the filter field's selected text; zero means no selection.
    pub selected_bytes: usize,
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
            Focus::Gear => self.handle_gear(key, modifiers),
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
            KeyCommand::Action(AppAction::CopyText | AppAction::CutText)
                if context.selected_bytes == 0 =>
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

    fn handle_gear(&mut self, key: Key, modifiers: Modifiers) -> KeyCommand {
        if modifiers.ctrl || modifiers.alt {
            return KeyCommand::Ignored;
        }
        match key {
            Key::Tab => {
                let direction = if modifiers.shift {
                    FocusDirection::Backward
                } else {
                    FocusDirection::Forward
                };
                self.toggle_focus();
                KeyCommand::Action(AppAction::CycleFocus(direction))
            }
            Key::Enter => KeyCommand::Action(AppAction::OpenSettings),
            Key::Escape => {
                self.focus = Focus::Filter;
                KeyCommand::Action(AppAction::ReturnFocusToFilter)
            }
            _ => KeyCommand::Ignored,
        }
    }
}

impl Default for Keyboard {
    fn default() -> Self {
        Self::new()
    }
}

/// Plain key-to-intent mapping for the filter-focused normal view.
///
/// Focus and context rules are applied by `Keyboard`, never by an adapter.
fn classify(key: Key, modifiers: Modifiers) -> KeyCommand {
    if modifiers.alt {
        return KeyCommand::Ignored;
    }
    if let Some(action) = app_action(key, modifiers) {
        return KeyCommand::Action(action);
    }
    if is_native_edit(key, modifiers) {
        return KeyCommand::FilterEdit;
    }
    KeyCommand::Ignored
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
            Key::Char('c') => Some(AppAction::CopyText),
            Key::Char('x') => Some(AppAction::CutText),
            Key::Char('v') => Some(AppAction::Paste),
            _ => None,
        };
    }

    None
}

/// Only the documented filter-field gestures remain native edits; every other
/// unhandled combination is inert rather than typed into the query.
fn is_native_edit(key: Key, modifiers: Modifiers) -> bool {
    if modifiers.ctrl {
        return matches!(
            (key, modifiers.shift),
            (Key::Char('a' | 'y' | 'z'), false) | (Key::Char('z'), true)
        );
    }
    matches!(
        key,
        Key::Char(_) | Key::Delete | Key::Home | Key::End | Key::Left | Key::Right
    )
}
