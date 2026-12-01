//! The global shortcut as a typed combination: the key, the modifiers held
//! with it, and the one text form the settings file stores.

use std::fmt;
use std::str::FromStr;

/// The modifier keys held while a keybind key is pressed.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct KeybindModifiers {
    pub ctrl: bool,
    pub alt: bool,
    pub shift: bool,
    pub win: bool,
}

/// A key that can be both captured from the UI and registered with the
/// operating system, named like the OS key code.
///
/// Keys that cannot be captured or registered are excluded: F25 and up, Fn,
/// Eject, Power, the clipboard keys, Escape, and the modifier keys.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum KeybindKey {
    KeyA,
    KeyB,
    KeyC,
    KeyD,
    KeyE,
    KeyF,
    KeyG,
    KeyH,
    KeyI,
    KeyJ,
    KeyK,
    KeyL,
    KeyM,
    KeyN,
    KeyO,
    KeyP,
    KeyQ,
    KeyR,
    KeyS,
    KeyT,
    KeyU,
    KeyV,
    KeyW,
    KeyX,
    KeyY,
    KeyZ,
    Digit0,
    Digit1,
    Digit2,
    Digit3,
    Digit4,
    Digit5,
    Digit6,
    Digit7,
    Digit8,
    Digit9,
    F1,
    F2,
    F3,
    F4,
    F5,
    F6,
    F7,
    F8,
    F9,
    F10,
    F11,
    F12,
    F13,
    F14,
    F15,
    F16,
    F17,
    F18,
    F19,
    F20,
    F21,
    F22,
    F23,
    F24,
    ArrowUp,
    ArrowDown,
    ArrowLeft,
    ArrowRight,
    Backquote,
    Minus,
    Equal,
    BracketLeft,
    BracketRight,
    Backslash,
    Semicolon,
    Quote,
    Comma,
    Period,
    Slash,
    IntlBackslash,
    Space,
    Tab,
    Enter,
    Backspace,
    Insert,
    Delete,
    Home,
    End,
    PageUp,
    PageDown,
    CapsLock,
    NumLock,
    ScrollLock,
    PrintScreen,
    Pause,
    ContextMenu,
    NumpadAdd,
    BrowserBack,
    BrowserForward,
    BrowserRefresh,
    BrowserSearch,
    BrowserHome,
    BrowserFavorites,
    BrowserStop,
    MediaPlayPause,
    MediaTrackNext,
    MediaTrackPrevious,
    MediaStop,
    AudioVolumeMute,
    AudioVolumeDown,
    AudioVolumeUp,
    LaunchMail,
    LaunchApp1,
    LaunchApp2,
    Help,
    Sleep,
}

impl KeybindKey {
    /// Every key in the set, in a stable order.
    pub const ALL: [KeybindKey; 112] = [
        Self::KeyA,
        Self::KeyB,
        Self::KeyC,
        Self::KeyD,
        Self::KeyE,
        Self::KeyF,
        Self::KeyG,
        Self::KeyH,
        Self::KeyI,
        Self::KeyJ,
        Self::KeyK,
        Self::KeyL,
        Self::KeyM,
        Self::KeyN,
        Self::KeyO,
        Self::KeyP,
        Self::KeyQ,
        Self::KeyR,
        Self::KeyS,
        Self::KeyT,
        Self::KeyU,
        Self::KeyV,
        Self::KeyW,
        Self::KeyX,
        Self::KeyY,
        Self::KeyZ,
        Self::Digit0,
        Self::Digit1,
        Self::Digit2,
        Self::Digit3,
        Self::Digit4,
        Self::Digit5,
        Self::Digit6,
        Self::Digit7,
        Self::Digit8,
        Self::Digit9,
        Self::F1,
        Self::F2,
        Self::F3,
        Self::F4,
        Self::F5,
        Self::F6,
        Self::F7,
        Self::F8,
        Self::F9,
        Self::F10,
        Self::F11,
        Self::F12,
        Self::F13,
        Self::F14,
        Self::F15,
        Self::F16,
        Self::F17,
        Self::F18,
        Self::F19,
        Self::F20,
        Self::F21,
        Self::F22,
        Self::F23,
        Self::F24,
        Self::ArrowUp,
        Self::ArrowDown,
        Self::ArrowLeft,
        Self::ArrowRight,
        Self::Backquote,
        Self::Minus,
        Self::Equal,
        Self::BracketLeft,
        Self::BracketRight,
        Self::Backslash,
        Self::Semicolon,
        Self::Quote,
        Self::Comma,
        Self::Period,
        Self::Slash,
        Self::IntlBackslash,
        Self::Space,
        Self::Tab,
        Self::Enter,
        Self::Backspace,
        Self::Insert,
        Self::Delete,
        Self::Home,
        Self::End,
        Self::PageUp,
        Self::PageDown,
        Self::CapsLock,
        Self::NumLock,
        Self::ScrollLock,
        Self::PrintScreen,
        Self::Pause,
        Self::ContextMenu,
        Self::NumpadAdd,
        Self::BrowserBack,
        Self::BrowserForward,
        Self::BrowserRefresh,
        Self::BrowserSearch,
        Self::BrowserHome,
        Self::BrowserFavorites,
        Self::BrowserStop,
        Self::MediaPlayPause,
        Self::MediaTrackNext,
        Self::MediaTrackPrevious,
        Self::MediaStop,
        Self::AudioVolumeMute,
        Self::AudioVolumeDown,
        Self::AudioVolumeUp,
        Self::LaunchMail,
        Self::LaunchApp1,
        Self::LaunchApp2,
        Self::Help,
        Self::Sleep,
    ];

    /// The key's spelling in a combo's text.
    fn text(self) -> &'static str {
        match self {
            Self::KeyA => "a",
            Self::KeyB => "b",
            Self::KeyC => "c",
            Self::KeyD => "d",
            Self::KeyE => "e",
            Self::KeyF => "f",
            Self::KeyG => "g",
            Self::KeyH => "h",
            Self::KeyI => "i",
            Self::KeyJ => "j",
            Self::KeyK => "k",
            Self::KeyL => "l",
            Self::KeyM => "m",
            Self::KeyN => "n",
            Self::KeyO => "o",
            Self::KeyP => "p",
            Self::KeyQ => "q",
            Self::KeyR => "r",
            Self::KeyS => "s",
            Self::KeyT => "t",
            Self::KeyU => "u",
            Self::KeyV => "v",
            Self::KeyW => "w",
            Self::KeyX => "x",
            Self::KeyY => "y",
            Self::KeyZ => "z",
            Self::Digit0 => "0",
            Self::Digit1 => "1",
            Self::Digit2 => "2",
            Self::Digit3 => "3",
            Self::Digit4 => "4",
            Self::Digit5 => "5",
            Self::Digit6 => "6",
            Self::Digit7 => "7",
            Self::Digit8 => "8",
            Self::Digit9 => "9",
            Self::F1 => "f1",
            Self::F2 => "f2",
            Self::F3 => "f3",
            Self::F4 => "f4",
            Self::F5 => "f5",
            Self::F6 => "f6",
            Self::F7 => "f7",
            Self::F8 => "f8",
            Self::F9 => "f9",
            Self::F10 => "f10",
            Self::F11 => "f11",
            Self::F12 => "f12",
            Self::F13 => "f13",
            Self::F14 => "f14",
            Self::F15 => "f15",
            Self::F16 => "f16",
            Self::F17 => "f17",
            Self::F18 => "f18",
            Self::F19 => "f19",
            Self::F20 => "f20",
            Self::F21 => "f21",
            Self::F22 => "f22",
            Self::F23 => "f23",
            Self::F24 => "f24",
            Self::ArrowUp => "up",
            Self::ArrowDown => "down",
            Self::ArrowLeft => "left",
            Self::ArrowRight => "right",
            Self::Backquote => "backquote",
            Self::Minus => "minus",
            Self::Equal => "equal",
            Self::BracketLeft => "bracketleft",
            Self::BracketRight => "bracketright",
            Self::Backslash => "backslash",
            Self::Semicolon => "semicolon",
            Self::Quote => "quote",
            Self::Comma => "comma",
            Self::Period => "period",
            Self::Slash => "slash",
            Self::IntlBackslash => "intlbackslash",
            Self::Space => "space",
            Self::Tab => "tab",
            Self::Enter => "enter",
            Self::Backspace => "backspace",
            Self::Insert => "insert",
            Self::Delete => "delete",
            Self::Home => "home",
            Self::End => "end",
            Self::PageUp => "pageup",
            Self::PageDown => "pagedown",
            Self::CapsLock => "capslock",
            Self::NumLock => "numlock",
            Self::ScrollLock => "scrolllock",
            Self::PrintScreen => "printscreen",
            Self::Pause => "pause",
            Self::ContextMenu => "contextmenu",
            Self::NumpadAdd => "numpadadd",
            Self::BrowserBack => "browserback",
            Self::BrowserForward => "browserforward",
            Self::BrowserRefresh => "browserrefresh",
            Self::BrowserSearch => "browsersearch",
            Self::BrowserHome => "browserhome",
            Self::BrowserFavorites => "browserfavorites",
            Self::BrowserStop => "browserstop",
            Self::MediaPlayPause => "mediaplaypause",
            Self::MediaTrackNext => "mediatracknext",
            Self::MediaTrackPrevious => "mediatrackprevious",
            Self::MediaStop => "mediastop",
            Self::AudioVolumeMute => "audiovolumemute",
            Self::AudioVolumeDown => "audiovolumedown",
            Self::AudioVolumeUp => "audiovolumeup",
            Self::LaunchMail => "launchmail",
            Self::LaunchApp1 => "launchapp1",
            Self::LaunchApp2 => "launchapp2",
            Self::Help => "help",
            Self::Sleep => "sleep",
        }
    }

    /// The inverse of `text`; a spelling the key set does not use is `None`.
    fn from_name(name: &str) -> Option<Self> {
        Self::ALL.iter().find(|key| key.text() == name).copied()
    }
}

/// The required global shortcut: the modifiers held while a key is pressed.
///
/// The combo has exactly one text form, the one `Display` writes: the
/// lowercase modifiers in the fixed `ctrl+alt+shift+win` order, then the
/// key, joined with `+`.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Keybind {
    modifiers: KeybindModifiers,
    key: KeybindKey,
}

impl Keybind {
    pub const fn new(modifiers: KeybindModifiers, key: KeybindKey) -> Self {
        Self { modifiers, key }
    }

    pub const fn modifiers(self) -> KeybindModifiers {
        self.modifiers
    }

    pub const fn key(self) -> KeybindKey {
        self.key
    }
}

impl Default for Keybind {
    fn default() -> Self {
        Self::new(
            KeybindModifiers {
                alt: true,
                ..KeybindModifiers::default()
            },
            KeybindKey::Backquote,
        )
    }
}

impl fmt::Display for Keybind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut parts = Vec::with_capacity(5);
        if self.modifiers.ctrl {
            parts.push("ctrl");
        }
        if self.modifiers.alt {
            parts.push("alt");
        }
        if self.modifiers.shift {
            parts.push("shift");
        }
        if self.modifiers.win {
            parts.push("win");
        }
        parts.push(self.key.text());
        write!(f, "{}", parts.join("+"))
    }
}

/// A combo text that is not a valid keybind.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct KeybindParseError;

impl fmt::Display for KeybindParseError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("invalid keybind")
    }
}

impl std::error::Error for KeybindParseError {}

/// The modifier token names, in the order they appear in a combo's text.
const MODIFIER_TOKENS: [&str; 4] = ["ctrl", "alt", "shift", "win"];

impl FromStr for Keybind {
    type Err = KeybindParseError;

    /// Accepts exactly what `Display` writes, ignoring ASCII case: zero to
    /// four modifier tokens in the fixed order, then exactly one key token.
    fn from_str(text: &str) -> Result<Self, Self::Err> {
        let mut modifiers = KeybindModifiers::default();
        // The highest modifier position consumed so far; `None` means none.
        // Modifier tokens must follow the fixed order, so a token that
        // repeats or arrives out of order is not a modifier, and no key
        // shares its name.
        let mut last_modifier = None;
        let mut key = None;

        for token in text.split('+') {
            let name = token.to_ascii_lowercase();
            if key.is_none()
                && let Some(index) = MODIFIER_TOKENS
                    .iter()
                    .position(|expected| *expected == name)
                && last_modifier.is_none_or(|last| index > last)
            {
                match index {
                    0 => modifiers.ctrl = true,
                    1 => modifiers.alt = true,
                    2 => modifiers.shift = true,
                    _ => modifiers.win = true,
                }
                last_modifier = Some(index);
                continue;
            }
            if key.is_some() {
                // A token after the key is a key that is not last.
                return Err(KeybindParseError);
            }
            key = Some(KeybindKey::from_name(&name).ok_or(KeybindParseError)?);
        }

        Ok(Self {
            modifiers,
            key: key.ok_or(KeybindParseError)?,
        })
    }
}

/// Outcome of registering the saved combo with the operating system.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum KeybindRegistration {
    Registered,
    Failed,
}

/// The keybind field shown while the saved combo is being registered.
///
/// A failed registration empties the displayed value and marks the field
/// required, without discarding the combo to retry on the next launch.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct KeybindField {
    saved: Keybind,
    registration: KeybindRegistration,
}

impl KeybindField {
    pub fn new(saved: Keybind) -> Self {
        Self {
            saved,
            registration: KeybindRegistration::Registered,
        }
    }

    /// Starts failed when a saved combo was rejected on launch.
    pub fn failed(saved: Keybind) -> Self {
        Self {
            saved,
            registration: KeybindRegistration::Failed,
        }
    }

    /// The saved combo, retained even while the field displays nothing.
    pub fn saved(&self) -> &Keybind {
        &self.saved
    }

    /// Empty while registration failed, so the field shows its placeholder.
    pub fn displayed(&self) -> String {
        match self.registration {
            KeybindRegistration::Registered => self.saved.to_string(),
            KeybindRegistration::Failed => String::new(),
        }
    }

    pub fn is_required(&self) -> bool {
        self.registration == KeybindRegistration::Failed
    }

    /// Records the outcome of registering the saved combo.
    ///
    /// Rebinding leaves this state alone: only a successful registration
    /// clears it, so a rejected combo keeps the required field visible.
    pub fn set_registration(&mut self, registration: KeybindRegistration) {
        self.registration = registration;
    }

    /// Accepts a rebind; the caller persists and registers it.
    pub fn rebind(&mut self, keybind: Keybind) {
        self.saved = keybind;
    }
}
