use std::str::FromStr;

use rappel_core::{Keybind, KeybindKey, KeybindModifiers, KeybindParseError};

const ALL_MODIFIERS: KeybindModifiers = KeybindModifiers {
    ctrl: true,
    alt: true,
    shift: true,
    win: true,
};

#[test]
fn the_default_keybind_writes_the_shipped_text() {
    assert_eq!(Keybind::default().to_string(), "alt+backquote");
}

#[test]
fn every_key_round_trips_through_its_text() {
    for key in KeybindKey::ALL {
        for modifiers in [KeybindModifiers::default(), ALL_MODIFIERS] {
            let keybind = Keybind::new(modifiers, key);
            assert_eq!(
                Keybind::from_str(&keybind.to_string()).expect("own text parses"),
                keybind,
                "{}",
                keybind
            );
        }
    }
}

#[test]
fn shipped_strings_parse_to_the_same_value() {
    assert_eq!(
        Keybind::from_str("alt+backquote").expect("shipped default"),
        Keybind::default()
    );
    assert_eq!(
        Keybind::from_str("ctrl+shift+k").expect("shipped combo"),
        Keybind::new(
            KeybindModifiers {
                ctrl: true,
                shift: true,
                ..KeybindModifiers::default()
            },
            KeybindKey::KeyK
        )
    );
    assert_eq!(
        Keybind::from_str("ctrl+alt+shift+f5").expect("shipped combo"),
        Keybind::new(
            KeybindModifiers {
                ctrl: true,
                alt: true,
                shift: true,
                ..KeybindModifiers::default()
            },
            KeybindKey::F5
        )
    );
    assert_eq!(
        Keybind::from_str("down").expect("shipped combo"),
        Keybind::new(KeybindModifiers::default(), KeybindKey::ArrowDown)
    );
    assert_eq!(
        Keybind::from_str("5").expect("shipped combo"),
        Keybind::new(KeybindModifiers::default(), KeybindKey::Digit5)
    );
    assert_eq!(
        Keybind::from_str("pageup").expect("shipped combo"),
        Keybind::new(KeybindModifiers::default(), KeybindKey::PageUp)
    );
}

#[test]
fn the_canonical_spellings_parse_and_display_in_the_canonical_order() {
    assert_eq!(
        Keybind::from_str("ctrl+equal").expect("canonical spelling"),
        Keybind::new(
            KeybindModifiers {
                ctrl: true,
                ..KeybindModifiers::default()
            },
            KeybindKey::Equal
        )
    );
    assert_eq!(
        Keybind::from_str("bracketleft").expect("canonical spelling"),
        Keybind::new(KeybindModifiers::default(), KeybindKey::BracketLeft)
    );
    assert_eq!(
        Keybind::from_str("contextmenu").expect("canonical spelling"),
        Keybind::new(KeybindModifiers::default(), KeybindKey::ContextMenu)
    );
    assert_eq!(
        Keybind::from_str("numpadadd").expect("canonical spelling"),
        Keybind::new(KeybindModifiers::default(), KeybindKey::NumpadAdd)
    );
    assert_eq!(
        Keybind::from_str("alt+win+k").expect("canonical spelling"),
        Keybind::new(
            KeybindModifiers {
                alt: true,
                win: true,
                ..KeybindModifiers::default()
            },
            KeybindKey::KeyK
        )
    );

    assert_eq!(
        Keybind::new(ALL_MODIFIERS, KeybindKey::KeyK).to_string(),
        "ctrl+alt+shift+win+k"
    );
}

#[test]
fn parsing_ignores_ascii_case() {
    assert_eq!(
        Keybind::from_str("CTRL+K").expect("uppercase"),
        Keybind::from_str("ctrl+k").expect("lowercase")
    );
}

#[test]
fn a_parse_error_displays_the_invalid_keybind_message() {
    assert_eq!(KeybindParseError.to_string(), "invalid keybind");

    let error = Keybind::from_str("ctrl+").expect_err("trailing plus is rejected");
    assert_eq!(error, KeybindParseError);
    assert_eq!(error.to_string(), "invalid keybind");
}

#[test]
fn text_that_is_not_a_keybind_is_rejected() {
    for text in [
        "",
        " ",
        "ctrl",
        "ctrl+alt",
        "k+ctrl",
        "alt+ctrl+k",
        "ctrl+ctrl+k",
        "win+alt+k",
        "super+k",
        "ctrl+ k",
        "ctrl+equals",
        "menu",
        "plus",
        "f25",
    ] {
        assert!(Keybind::from_str(text).is_err(), "rejected: {text:?}");
    }
}
