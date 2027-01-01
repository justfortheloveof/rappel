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

macro_rules! keybind_keys {
    ($($variant:ident => $spelling:literal),+ $(,)?) => {
        /// A key that can be both captured from the UI and registered with the
        /// operating system, named like the OS key code.
        ///
        /// Keys that cannot be captured or registered are excluded: F25 and up, Fn,
        /// Eject, Power, the clipboard keys, Escape, and the modifier keys.
        #[derive(Clone, Copy, Debug, Eq, PartialEq)]
        pub enum KeybindKey {
            $($variant,)+
        }

        impl KeybindKey {
            /// Every key in the set, in a stable order.
            pub const ALL: [KeybindKey; { keybind_keys!(@count $($variant),+) }] = [
                $(Self::$variant,)+
            ];

            /// The key's spelling in a combo's text.
            fn text(self) -> &'static str {
                match self {
                    $(Self::$variant => $spelling,)+
                }
            }

            /// The inverse of `text`; a spelling the key set does not use is `None`.
            fn from_name(name: &str) -> Option<Self> {
                Self::ALL.iter().find(|key| key.text() == name).copied()
            }
        }
    };
    (@count $($variant:ident),+) => {
        <[()]>::len(&[$(keybind_keys!(@unit $variant)),+])
    };
    (@unit $variant:ident) => {
        ()
    };
}

keybind_keys! {
    KeyA => "a",
    KeyB => "b",
    KeyC => "c",
    KeyD => "d",
    KeyE => "e",
    KeyF => "f",
    KeyG => "g",
    KeyH => "h",
    KeyI => "i",
    KeyJ => "j",
    KeyK => "k",
    KeyL => "l",
    KeyM => "m",
    KeyN => "n",
    KeyO => "o",
    KeyP => "p",
    KeyQ => "q",
    KeyR => "r",
    KeyS => "s",
    KeyT => "t",
    KeyU => "u",
    KeyV => "v",
    KeyW => "w",
    KeyX => "x",
    KeyY => "y",
    KeyZ => "z",
    Digit0 => "0",
    Digit1 => "1",
    Digit2 => "2",
    Digit3 => "3",
    Digit4 => "4",
    Digit5 => "5",
    Digit6 => "6",
    Digit7 => "7",
    Digit8 => "8",
    Digit9 => "9",
    F1 => "f1",
    F2 => "f2",
    F3 => "f3",
    F4 => "f4",
    F5 => "f5",
    F6 => "f6",
    F7 => "f7",
    F8 => "f8",
    F9 => "f9",
    F10 => "f10",
    F11 => "f11",
    F12 => "f12",
    F13 => "f13",
    F14 => "f14",
    F15 => "f15",
    F16 => "f16",
    F17 => "f17",
    F18 => "f18",
    F19 => "f19",
    F20 => "f20",
    F21 => "f21",
    F22 => "f22",
    F23 => "f23",
    F24 => "f24",
    ArrowUp => "up",
    ArrowDown => "down",
    ArrowLeft => "left",
    ArrowRight => "right",
    Backquote => "backquote",
    Minus => "minus",
    Equal => "equal",
    BracketLeft => "bracketleft",
    BracketRight => "bracketright",
    Backslash => "backslash",
    Semicolon => "semicolon",
    Quote => "quote",
    Comma => "comma",
    Period => "period",
    Slash => "slash",
    IntlBackslash => "intlbackslash",
    Space => "space",
    Tab => "tab",
    Enter => "enter",
    Backspace => "backspace",
    Insert => "insert",
    Delete => "delete",
    Home => "home",
    End => "end",
    PageUp => "pageup",
    PageDown => "pagedown",
    CapsLock => "capslock",
    NumLock => "numlock",
    ScrollLock => "scrolllock",
    PrintScreen => "printscreen",
    Pause => "pause",
    ContextMenu => "contextmenu",
    NumpadAdd => "numpadadd",
    BrowserBack => "browserback",
    BrowserForward => "browserforward",
    BrowserRefresh => "browserrefresh",
    BrowserSearch => "browsersearch",
    BrowserHome => "browserhome",
    BrowserFavorites => "browserfavorites",
    BrowserStop => "browserstop",
    MediaPlayPause => "mediaplaypause",
    MediaTrackNext => "mediatracknext",
    MediaTrackPrevious => "mediatrackprevious",
    MediaStop => "mediastop",
    AudioVolumeMute => "audiovolumemute",
    AudioVolumeDown => "audiovolumedown",
    AudioVolumeUp => "audiovolumeup",
    LaunchMail => "launchmail",
    LaunchApp1 => "launchapp1",
    LaunchApp2 => "launchapp2",
    Help => "help",
    Sleep => "sleep",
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
                ctrl: true,
                alt: true,
                ..KeybindModifiers::default()
            },
            KeybindKey::KeyH,
        )
    }
}

impl fmt::Display for Keybind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut separator = "";
        for (enabled, token) in [
            (self.modifiers.ctrl, "ctrl"),
            (self.modifiers.alt, "alt"),
            (self.modifiers.shift, "shift"),
            (self.modifiers.win, "win"),
        ] {
            if enabled {
                f.write_str(separator)?;
                f.write_str(token)?;
                separator = "+";
            }
        }
        f.write_str(separator)?;
        f.write_str(self.key.text())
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
