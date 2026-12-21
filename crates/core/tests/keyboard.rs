use rappel_core::{
    AppAction, Focus, FocusDirection, InterfaceScaleStep, Key, KeyCommand, KeyContext, Keyboard,
    Modifiers, Navigation,
};

fn no_modifiers() -> Modifiers {
    Modifiers::default()
}

fn context(has_highlight: bool) -> KeyContext {
    KeyContext { has_highlight }
}

fn gear_keyboard(context: KeyContext) -> Keyboard {
    let mut keyboard = Keyboard::new();
    keyboard.handle(Key::Tab, no_modifiers(), context);
    assert_eq!(keyboard.focus(), Focus::Gear);
    keyboard
}

fn assert_gear_falls_through(key: Key, modifiers: Modifiers, context: KeyContext) -> KeyCommand {
    let mut filter = Keyboard::new();
    let expected = filter.handle(key, modifiers, context);
    assert_eq!(filter.focus(), Focus::Filter);

    let mut gear = gear_keyboard(context);
    let actual = gear.handle(key, modifiers, context);
    assert_eq!(
        actual, expected,
        "{key:?} {modifiers:?} on the gear must match filter classification"
    );
    assert_eq!(
        gear.focus(),
        Focus::Filter,
        "{key:?} {modifiers:?} on the gear must move focus to the filter"
    );
    actual
}

#[test]
fn up_and_down_move_the_highlight_and_clamp_without_wrapping() {
    let mut keyboard = Keyboard::new();
    let shift = Modifiers {
        shift: true,
        ..Modifiers::default()
    };
    let alt = Modifiers {
        alt: true,
        ..Modifiers::default()
    };
    let alt_shift = Modifiers {
        alt: true,
        shift: true,
        ..Modifiers::default()
    };
    let ctrl = Modifiers {
        ctrl: true,
        ..Modifiers::default()
    };
    let ctrl_shift = Modifiers {
        ctrl: true,
        shift: true,
        ..Modifiers::default()
    };
    let ctrl_alt = Modifiers {
        ctrl: true,
        alt: true,
        ..Modifiers::default()
    };

    for modifiers in [no_modifiers(), shift, alt, alt_shift] {
        assert_eq!(
            keyboard.handle(Key::Up, modifiers, context(true)),
            KeyCommand::Action(AppAction::MoveHighlight(Navigation::Previous)),
            "Up {modifiers:?} must navigate"
        );
        assert_eq!(
            keyboard.handle(Key::Down, modifiers, context(true)),
            KeyCommand::Action(AppAction::MoveHighlight(Navigation::Next)),
            "Down {modifiers:?} must navigate"
        );
    }

    for modifiers in [ctrl, ctrl_shift] {
        assert_eq!(
            keyboard.handle(Key::Up, modifiers, context(true)),
            KeyCommand::FilterEdit,
            "Up {modifiers:?} is a native filter edit"
        );
        assert_eq!(
            keyboard.handle(Key::Down, modifiers, context(true)),
            KeyCommand::FilterEdit,
            "Down {modifiers:?} is a native filter edit"
        );
    }

    assert_eq!(
        keyboard.handle(Key::Up, ctrl_alt, context(true)),
        KeyCommand::Ignored,
        "Ctrl+Alt+Up is not one of the native edits"
    );
}

#[test]
fn paging_moves_one_viewport_without_rerunning_the_filter() {
    let mut keyboard = Keyboard::new();
    let shift = Modifiers {
        shift: true,
        ..Modifiers::default()
    };
    let alt = Modifiers {
        alt: true,
        ..Modifiers::default()
    };
    let ctrl = Modifiers {
        ctrl: true,
        ..Modifiers::default()
    };

    for modifiers in [no_modifiers(), shift, alt] {
        assert_eq!(
            keyboard.handle(Key::PageDown, modifiers, context(true)),
            KeyCommand::Action(AppAction::MoveHighlight(Navigation::PageDown)),
            "PageDown {modifiers:?} must page"
        );
        assert_eq!(
            keyboard.handle(Key::PageUp, modifiers, context(true)),
            KeyCommand::Action(AppAction::MoveHighlight(Navigation::PageUp)),
            "PageUp {modifiers:?} must page"
        );
    }

    for key in [Key::PageUp, Key::PageDown] {
        assert_eq!(
            keyboard.handle(key, ctrl, context(true)),
            KeyCommand::Ignored,
            "Ctrl+{key:?} is not one of the native edits"
        );
    }
}

#[test]
fn enter_selects_while_escape_and_ctrl_f_only_signal() {
    let mut keyboard = Keyboard::new();
    let shift = Modifiers {
        shift: true,
        ..Modifiers::default()
    };
    let alt = Modifiers {
        alt: true,
        ..Modifiers::default()
    };
    let ctrl = Modifiers {
        ctrl: true,
        ..Modifiers::default()
    };
    let ctrl_shift = Modifiers {
        ctrl: true,
        shift: true,
        ..Modifiers::default()
    };
    let ctrl_alt = Modifiers {
        ctrl: true,
        alt: true,
        ..Modifiers::default()
    };

    for modifiers in [no_modifiers(), shift, alt] {
        assert_eq!(
            keyboard.handle(Key::Enter, modifiers, context(true)),
            KeyCommand::Action(AppAction::Select),
            "Enter {modifiers:?} must select"
        );
    }
    for modifiers in [no_modifiers(), shift, alt] {
        assert_eq!(
            keyboard.handle(Key::Escape, modifiers, context(true)),
            KeyCommand::Action(AppAction::Close),
            "Escape {modifiers:?} must close"
        );
    }

    for modifiers in [ctrl, ctrl_shift, ctrl_alt] {
        assert_eq!(
            keyboard.handle(Key::Char('f'), modifiers, context(true)),
            KeyCommand::Action(AppAction::ToggleFilterMode),
            "Ctrl+F {modifiers:?} must toggle the filter mode"
        );
    }
    assert_eq!(
        keyboard.handle(Key::Enter, ctrl, context(true)),
        KeyCommand::Ignored,
        "Ctrl+Enter is not a Selection"
    );

    assert_eq!(
        keyboard.handle(Key::Enter, no_modifiers(), context(false)),
        KeyCommand::Ignored,
        "no highlighted Entry means no Selection"
    );
}

#[test]
fn tab_and_shift_tab_cycle_only_between_filter_and_gear() {
    let mut keyboard = Keyboard::new();
    assert_eq!(keyboard.focus(), Focus::Filter);
    let shift = Modifiers {
        shift: true,
        ..Modifiers::default()
    };

    assert_eq!(
        keyboard.handle(Key::Tab, no_modifiers(), context(true)),
        KeyCommand::Action(AppAction::CycleFocus(FocusDirection::Forward))
    );
    assert_eq!(keyboard.focus(), Focus::Gear);
    assert_eq!(
        keyboard.handle(Key::Tab, no_modifiers(), context(true)),
        KeyCommand::Action(AppAction::CycleFocus(FocusDirection::Forward))
    );
    assert_eq!(keyboard.focus(), Focus::Filter);

    assert_eq!(
        keyboard.handle(Key::Tab, shift, context(true)),
        KeyCommand::Action(AppAction::CycleFocus(FocusDirection::Backward))
    );
    assert_eq!(keyboard.focus(), Focus::Gear);
    assert_eq!(
        keyboard.handle(Key::Tab, shift, context(true)),
        KeyCommand::Action(AppAction::CycleFocus(FocusDirection::Backward))
    );
    assert_eq!(keyboard.focus(), Focus::Filter);
}

#[test]
fn focus_filter_returns_focus_from_gear_and_keeps_filter_focus() {
    let mut keyboard = gear_keyboard(context(true));
    assert_eq!(keyboard.focus(), Focus::Gear);

    keyboard.focus_filter();
    assert_eq!(
        keyboard.focus(),
        Focus::Filter,
        "focus_filter must return focus from the gear to the filter"
    );

    keyboard.focus_filter();
    assert_eq!(
        keyboard.focus(),
        Focus::Filter,
        "focus_filter must leave focus on the filter"
    );
}

#[test]
fn standalone_modifier_on_gear_is_ignored_and_keeps_gear_focus() {
    for modifiers in [
        Modifiers::default(),
        Modifiers {
            ctrl: true,
            ..Modifiers::default()
        },
        Modifiers {
            shift: true,
            ..Modifiers::default()
        },
        Modifiers {
            alt: true,
            ..Modifiers::default()
        },
        Modifiers {
            meta: true,
            ..Modifiers::default()
        },
    ] {
        let mut keyboard = Keyboard::new();
        keyboard.handle(Key::Tab, no_modifiers(), context(true));
        assert_eq!(keyboard.focus(), Focus::Gear);
        assert_eq!(
            keyboard.handle(Key::Modifier, modifiers, context(true)),
            KeyCommand::Ignored,
            "standalone modifier {modifiers:?} must be ignored on the gear"
        );
        assert_eq!(keyboard.focus(), Focus::Gear);
    }
}

#[test]
fn tab_and_shift_tab_on_gear_move_focus_to_filter_and_cycle_focus() {
    let shift = Modifiers {
        shift: true,
        ..Modifiers::default()
    };
    for (modifiers, direction) in [
        (no_modifiers(), FocusDirection::Forward),
        (shift, FocusDirection::Backward),
    ] {
        let mut keyboard = Keyboard::new();
        keyboard.handle(Key::Tab, no_modifiers(), context(true));
        assert_eq!(keyboard.focus(), Focus::Gear);
        assert_eq!(
            keyboard.handle(Key::Tab, modifiers, context(true)),
            KeyCommand::Action(AppAction::CycleFocus(direction)),
            "Tab {modifiers:?} on the gear must cycle focus {direction:?}"
        );
        assert_eq!(keyboard.focus(), Focus::Filter);
    }
}

#[test]
fn ctrl_tab_on_gear_falls_through_to_filter_rules() {
    let ctrl = Modifiers {
        ctrl: true,
        ..Modifiers::default()
    };
    let ctrl_shift = Modifiers {
        ctrl: true,
        shift: true,
        ..Modifiers::default()
    };

    for modifiers in [ctrl, ctrl_shift] {
        let mut keyboard = Keyboard::new();
        keyboard.handle(Key::Tab, no_modifiers(), context(true));
        assert_eq!(keyboard.focus(), Focus::Gear);
        assert_eq!(
            keyboard.handle(Key::Tab, modifiers, context(true)),
            KeyCommand::Ignored,
            "Ctrl+Tab {modifiers:?} on the gear must classify as ignored on the filter"
        );
        assert_eq!(keyboard.focus(), Focus::Filter);
    }
}

#[test]
fn enter_and_space_on_gear_open_settings_and_keep_gear_focus() {
    let shift = Modifiers {
        shift: true,
        ..Modifiers::default()
    };
    for (key, modifiers) in [
        (Key::Enter, no_modifiers()),
        (Key::Enter, shift),
        (Key::Char(' '), no_modifiers()),
        (Key::Char(' '), shift),
    ] {
        let mut keyboard = gear_keyboard(context(true));
        assert_eq!(
            keyboard.handle(key, modifiers, context(true)),
            KeyCommand::Action(AppAction::OpenSettings),
            "{key:?} {modifiers:?} on the gear must open settings"
        );
        assert_eq!(keyboard.focus(), Focus::Gear);
    }
}

#[test]
fn modified_enter_and_space_on_gear_do_not_open_settings_and_fall_through() {
    let ctrl = Modifiers {
        ctrl: true,
        ..Modifiers::default()
    };
    let alt = Modifiers {
        alt: true,
        ..Modifiers::default()
    };

    for (key, modifiers, has_highlight) in [
        (Key::Enter, ctrl, true),
        (Key::Enter, ctrl, false),
        (Key::Char(' '), ctrl, true),
        (Key::Char(' '), ctrl, false),
        (Key::Char(' '), alt, true),
        (Key::Char(' '), alt, false),
    ] {
        let command = assert_gear_falls_through(key, modifiers, context(has_highlight));
        assert_eq!(
            command,
            KeyCommand::Ignored,
            "{key:?} {modifiers:?} must not open settings"
        );
    }

    let command = assert_gear_falls_through(Key::Enter, alt, context(true));
    assert_eq!(command, KeyCommand::Action(AppAction::Select));
    let command = assert_gear_falls_through(Key::Enter, alt, context(false));
    assert_eq!(command, KeyCommand::Ignored);
}

#[test]
fn escape_on_gear_returns_focus_to_filter_without_closing() {
    let shift = Modifiers {
        shift: true,
        ..Modifiers::default()
    };
    for modifiers in [no_modifiers(), shift] {
        let mut keyboard = gear_keyboard(context(true));
        let command = keyboard.handle(Key::Escape, modifiers, context(true));
        assert_eq!(
            command,
            KeyCommand::Action(AppAction::ReturnFocusToFilter),
            "Escape {modifiers:?} on the gear must return focus to the filter"
        );
        assert_ne!(command, KeyCommand::Action(AppAction::Close));
        assert_eq!(keyboard.focus(), Focus::Filter);
    }
}

#[test]
fn modified_escape_on_gear_falls_through_to_filter_rules() {
    let ctrl = Modifiers {
        ctrl: true,
        ..Modifiers::default()
    };
    let alt = Modifiers {
        alt: true,
        ..Modifiers::default()
    };

    assert_eq!(
        assert_gear_falls_through(Key::Escape, ctrl, context(true)),
        KeyCommand::Ignored
    );
    assert_eq!(
        assert_gear_falls_through(Key::Escape, alt, context(true)),
        KeyCommand::Action(AppAction::Close)
    );
}

#[test]
fn gear_focus_type_through_moves_focus_to_filter_and_classifies_there() {
    let none = no_modifiers();
    let shift = Modifiers {
        shift: true,
        ..none
    };
    let ctrl = Modifiers { ctrl: true, ..none };
    let alt = Modifiers { alt: true, ..none };

    let cases: &[(Key, Modifiers, KeyCommand)] = &[
        (Key::Char('a'), none, KeyCommand::FilterEdit),
        (Key::Char('a'), shift, KeyCommand::FilterEdit),
        (Key::Text, none, KeyCommand::FilterEdit),
        (Key::Backspace, none, KeyCommand::FilterEdit),
        (Key::Delete, none, KeyCommand::FilterEdit),
        (Key::Left, none, KeyCommand::FilterEdit),
        (Key::Right, none, KeyCommand::FilterEdit),
        (Key::Home, none, KeyCommand::FilterEdit),
        (Key::End, none, KeyCommand::FilterEdit),
        (
            Key::Up,
            none,
            KeyCommand::Action(AppAction::MoveHighlight(Navigation::Previous)),
        ),
        (
            Key::Down,
            none,
            KeyCommand::Action(AppAction::MoveHighlight(Navigation::Next)),
        ),
        (
            Key::PageUp,
            none,
            KeyCommand::Action(AppAction::MoveHighlight(Navigation::PageUp)),
        ),
        (
            Key::PageDown,
            none,
            KeyCommand::Action(AppAction::MoveHighlight(Navigation::PageDown)),
        ),
        (Key::Char('a'), ctrl, KeyCommand::FilterEdit),
        (Key::Char('c'), ctrl, KeyCommand::FilterEdit),
        (Key::Char('x'), ctrl, KeyCommand::FilterEdit),
        (Key::Char('v'), ctrl, KeyCommand::FilterEdit),
        (Key::Char('z'), ctrl, KeyCommand::FilterEdit),
        (
            Key::Char('f'),
            ctrl,
            KeyCommand::Action(AppAction::ToggleFilterMode),
        ),
        (Key::Function(4), none, KeyCommand::Ignored),
        (Key::Insert, none, KeyCommand::Ignored),
        (Key::Insert, ctrl, KeyCommand::Ignored),
        (Key::Other, none, KeyCommand::Ignored),
        (Key::Other, ctrl, KeyCommand::Ignored),
        (Key::Other, alt, KeyCommand::Ignored),
        (Key::Copy, none, KeyCommand::FilterEdit),
        (Key::Copy, ctrl, KeyCommand::FilterEdit),
        (Key::Cut, ctrl, KeyCommand::FilterEdit),
        (Key::Paste, ctrl, KeyCommand::FilterEdit),
    ];

    for &(key, modifiers, expected) in cases {
        let command = assert_gear_falls_through(key, modifiers, context(true));
        assert_eq!(
            command, expected,
            "{key:?} {modifiers:?} on the gear must classify as filter-focused"
        );
    }

    assert_eq!(
        assert_gear_falls_through(Key::Up, none, context(false)),
        KeyCommand::Ignored,
        "navigation still moves focus even without a highlighted Entry"
    );
}

#[test]
fn native_filter_edits_are_left_to_the_widget_and_a_query_change_resets_highlight() {
    let mut keyboard = Keyboard::new();
    let none = no_modifiers();
    let shift = Modifiers {
        shift: true,
        ..none
    };
    let ctrl = Modifiers { ctrl: true, ..none };
    let ctrl_shift = Modifiers {
        ctrl: true,
        shift: true,
        ..none
    };
    let alt = Modifiers { alt: true, ..none };
    let alt_shift = Modifiers {
        alt: true,
        shift: true,
        ..none
    };
    let ctrl_alt = Modifiers {
        ctrl: true,
        alt: true,
        ..none
    };

    let mut assert_edits = |entries: &[(Key, Modifiers)]| {
        for &(key, modifiers) in entries {
            assert_eq!(
                keyboard.handle(key, modifiers, context(true)),
                KeyCommand::FilterEdit,
                "{key:?} {modifiers:?} must stay a native filter edit"
            );
        }
    };

    // Typed characters, including Space, and the caret keys, with no modifier
    // or Shift alone.
    for modifiers in [none, shift] {
        assert_edits(&[
            (Key::Char('a'), modifiers),
            (Key::Char(' '), modifiers),
            (Key::Backspace, modifiers),
            (Key::Delete, modifiers),
            (Key::Home, modifiers),
            (Key::End, modifiers),
            (Key::Left, modifiers),
            (Key::Right, modifiers),
        ]);
    }

    // Ctrl, with or without Shift: movement inside the query.
    for modifiers in [ctrl, ctrl_shift] {
        assert_edits(&[
            (Key::Backspace, modifiers),
            (Key::Delete, modifiers),
            (Key::Left, modifiers),
            (Key::Right, modifiers),
            (Key::Home, modifiers),
            (Key::End, modifiers),
            (Key::Up, modifiers),
            (Key::Down, modifiers),
        ]);
    }

    for modifiers in [alt, alt_shift] {
        assert_edits(&[(Key::Left, modifiers), (Key::Right, modifiers)]);
    }
    assert_edits(&[(Key::Backspace, alt), (Key::Delete, alt)]);

    for modifiers in [ctrl, ctrl_shift] {
        for letter in [
            'a', 'h', 'k', 'u', 'w', 'y', 'z', 'A', 'H', 'K', 'U', 'W', 'Y', 'Z',
        ] {
            assert_edits(&[(Key::Char(letter), modifiers)]);
        }
    }

    // Ctrl+Alt has a shorter set than Ctrl alone: the redo letter is not one.
    for letter in ['a', 'h', 'k', 'u', 'w', 'y'] {
        assert_edits(&[(Key::Char(letter), ctrl_alt)]);
    }
    assert_edits(&[(Key::Text, none)]);

    for modifiers in [ctrl, alt, shift, ctrl_shift, alt_shift, ctrl_alt] {
        assert_eq!(
            keyboard.handle(Key::Text, modifiers, context(true)),
            KeyCommand::Ignored,
            "Key::Text {modifiers:?} must not be a native filter edit"
        );
    }

    assert_eq!(
        keyboard.handle(Key::Char('z'), ctrl_alt, context(true)),
        KeyCommand::Ignored,
        "Ctrl+Alt+Z is not a native edit"
    );
}

#[test]
fn clipboard_gestures_edit_the_filter_and_type_through_from_the_gear() {
    let mut keyboard = Keyboard::new();
    let ctrl = Modifiers {
        ctrl: true,
        ..Modifiers::default()
    };
    let shift = Modifiers {
        shift: true,
        ..Modifiers::default()
    };

    for (key, modifiers) in [
        (Key::Copy, no_modifiers()),
        (Key::Copy, ctrl),
        (Key::Cut, ctrl),
        (Key::Paste, ctrl),
        (Key::Copy, shift),
    ] {
        assert_eq!(
            keyboard.handle(key, modifiers, context(true)),
            KeyCommand::FilterEdit,
            "{key:?} {modifiers:?} must be a native filter edit"
        );
    }

    for (key, modifiers) in [
        (Key::Copy, no_modifiers()),
        (Key::Copy, ctrl),
        (Key::Copy, shift),
        (Key::Cut, ctrl),
        (Key::Paste, ctrl),
    ] {
        assert_eq!(
            assert_gear_falls_through(key, modifiers, context(true)),
            KeyCommand::FilterEdit,
            "gear focus must type through {key:?} {modifiers:?} as a filter edit"
        );
    }
}

#[test]
fn ignored_keys_leave_the_query_results_highlight_and_focus_untouched() {
    let mut keyboard = Keyboard::new();
    let ctrl = Modifiers {
        ctrl: true,
        ..Modifiers::default()
    };
    let alt = Modifiers {
        alt: true,
        ..Modifiers::default()
    };
    let alt_shift = Modifiers {
        alt: true,
        shift: true,
        ..Modifiers::default()
    };

    for (key, modifiers) in [
        (Key::Char('n'), ctrl),
        (Key::Char('s'), ctrl),
        (Key::Char('p'), ctrl),
        (Key::Char('q'), ctrl),
        (Key::Char('b'), ctrl),
        (Key::Char('c'), alt),
        (Key::Char('c'), alt_shift),
        (Key::Char('z'), alt),
        (Key::Insert, no_modifiers()),
        (Key::Insert, ctrl),
        (Key::Function(1), no_modifiers()),
        (Key::Function(5), ctrl),
        (Key::Function(4), alt),
        (Key::Tab, ctrl),
        (Key::Char(' '), ctrl),
        (Key::Other, no_modifiers()),
        (Key::Other, ctrl),
        (Key::Other, alt),
    ] {
        assert_eq!(
            keyboard.handle(key, modifiers, context(true)),
            KeyCommand::Ignored,
            "{key:?} {modifiers:?} must be ignored"
        );
    }

    assert_eq!(keyboard.focus(), Focus::Filter);
}

fn ctrl_only() -> Modifiers {
    Modifiers {
        ctrl: true,
        ..Modifiers::default()
    }
}

fn zoom_shortcuts() -> [(Key, InterfaceScaleStep); 3] {
    [
        (Key::Char('='), InterfaceScaleStep::In),
        (Key::Char('-'), InterfaceScaleStep::Out),
        (Key::Char('0'), InterfaceScaleStep::Reset),
    ]
}

#[test]
fn filter_focus_zoom_shortcuts_are_actions_and_keep_focus() {
    let mut keyboard = Keyboard::new();

    for (key, step) in zoom_shortcuts() {
        assert_eq!(
            keyboard.handle(key, ctrl_only(), context(true)),
            KeyCommand::Action(AppAction::Zoom(step)),
            "{key:?} with Ctrl must zoom"
        );
        assert_eq!(keyboard.focus(), Focus::Filter);
    }
}

#[test]
fn gear_focus_zoom_shortcuts_are_actions_and_keep_focus() {
    let mut keyboard = Keyboard::new();
    keyboard.handle(Key::Tab, no_modifiers(), context(true));
    assert_eq!(keyboard.focus(), Focus::Gear);

    for (key, step) in zoom_shortcuts() {
        assert_eq!(
            keyboard.handle(key, ctrl_only(), context(true)),
            KeyCommand::Action(AppAction::Zoom(step)),
            "{key:?} with Ctrl must zoom"
        );
        assert_eq!(keyboard.focus(), Focus::Gear);
    }
}

fn rejected_zoom_gestures() -> [(Key, Modifiers); 16] {
    let none = no_modifiers();
    let shift = Modifiers {
        shift: true,
        ..none
    };
    let ctrl = ctrl_only();
    let ctrl_shift = Modifiers {
        ctrl: true,
        shift: true,
        ..none
    };
    let ctrl_alt = Modifiers {
        ctrl: true,
        alt: true,
        ..none
    };
    let ctrl_meta = Modifiers {
        ctrl: true,
        meta: true,
        ..none
    };
    [
        (Key::Char('='), ctrl_shift),
        (Key::Char('+'), ctrl),
        (Key::Char('+'), ctrl_shift),
        (Key::Char('-'), ctrl_shift),
        (Key::Char('='), ctrl_alt),
        (Key::Char('-'), ctrl_alt),
        (Key::Char('0'), ctrl_alt),
        (Key::Char('0'), ctrl_shift),
        (Key::Char('='), ctrl_meta),
        (Key::Char('-'), ctrl_meta),
        (Key::Char('0'), ctrl_meta),
        (Key::Char('='), none),
        (Key::Char('-'), none),
        (Key::Char('0'), none),
        (Key::Char('='), shift),
        (Key::Char('0'), shift),
    ]
}

#[test]
fn rejected_zoom_variants_do_not_zoom_in_filter_focus() {
    let mut keyboard = Keyboard::new();

    for (key, modifiers) in rejected_zoom_gestures() {
        let command = keyboard.handle(key, modifiers, context(true));
        assert!(
            !matches!(command, KeyCommand::Action(AppAction::Zoom(_))),
            "{key:?} {modifiers:?} must not zoom"
        );
        assert_eq!(keyboard.focus(), Focus::Filter);
    }
}

#[test]
fn rejected_zoom_variants_do_not_zoom_in_gear_focus() {
    for (key, modifiers) in rejected_zoom_gestures() {
        let command = assert_gear_falls_through(key, modifiers, context(true));
        assert!(
            !matches!(command, KeyCommand::Action(AppAction::Zoom(_))),
            "{key:?} {modifiers:?} must not zoom"
        );
    }
}

#[test]
fn without_a_highlighted_entry_navigation_and_selection_are_no_ops() {
    let mut keyboard = Keyboard::new();

    for key in [Key::Up, Key::Down, Key::PageUp, Key::PageDown, Key::Enter] {
        assert_eq!(
            keyboard.handle(key, no_modifiers(), context(false)),
            KeyCommand::Ignored,
            "{key:?} must be inert with no highlighted Entry"
        );
    }
}
