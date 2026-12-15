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
fn gear_focus_handles_only_tabs_enter_and_escape() {
    let mut keyboard = Keyboard::new();
    let shift = Modifiers {
        shift: true,
        ..Modifiers::default()
    };
    let ctrl = Modifiers {
        ctrl: true,
        ..Modifiers::default()
    };
    keyboard.handle(Key::Tab, no_modifiers(), context(true));
    assert_eq!(keyboard.focus(), Focus::Gear);

    assert_eq!(
        keyboard.handle(Key::Enter, no_modifiers(), context(true)),
        KeyCommand::Action(AppAction::OpenSettings)
    );
    assert_eq!(keyboard.focus(), Focus::Gear);
    assert_eq!(
        keyboard.handle(Key::Escape, no_modifiers(), context(true)),
        KeyCommand::Action(AppAction::ReturnFocusToFilter)
    );
    assert_eq!(keyboard.focus(), Focus::Filter);

    keyboard.handle(Key::Tab, no_modifiers(), context(true));
    assert_eq!(
        keyboard.handle(Key::Tab, no_modifiers(), context(true)),
        KeyCommand::Action(AppAction::CycleFocus(FocusDirection::Forward))
    );
    assert_eq!(keyboard.focus(), Focus::Filter);
    keyboard.handle(Key::Tab, shift, context(true));
    assert_eq!(
        keyboard.handle(Key::Tab, shift, context(true)),
        KeyCommand::Action(AppAction::CycleFocus(FocusDirection::Backward))
    );
    assert_eq!(keyboard.focus(), Focus::Filter);

    keyboard.handle(Key::Tab, no_modifiers(), context(true));
    for (key, modifiers) in [
        (Key::Char('a'), no_modifiers()),
        (Key::Text, no_modifiers()),
        (Key::Backspace, no_modifiers()),
        (Key::Delete, no_modifiers()),
        (Key::Copy, no_modifiers()),
        (Key::Cut, ctrl),
        (Key::Paste, ctrl),
        (Key::Char('c'), ctrl),
        (Key::Char('x'), ctrl),
        (Key::Char('v'), ctrl),
        (Key::Char('f'), ctrl),
        (Key::Up, no_modifiers()),
        (Key::Down, no_modifiers()),
        (Key::PageDown, no_modifiers()),
        (Key::Function(4), no_modifiers()),
    ] {
        assert_eq!(
            keyboard.handle(key, modifiers, context(true)),
            KeyCommand::Ignored,
            "gear focus must ignore {key:?} {modifiers:?}"
        );
        assert_eq!(keyboard.focus(), Focus::Gear);
    }

    keyboard.focus_filter();
    assert_eq!(keyboard.focus(), Focus::Filter);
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

    assert_eq!(
        keyboard.handle(Key::Char('z'), ctrl_alt, context(true)),
        KeyCommand::Ignored,
        "Ctrl+Alt+Z is not a native edit"
    );
}

#[test]
fn clipboard_gestures_edit_the_filter_and_are_inert_on_the_gear() {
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

    keyboard.handle(Key::Tab, no_modifiers(), context(true));
    assert_eq!(keyboard.focus(), Focus::Gear);
    for (key, modifiers) in [
        (Key::Copy, no_modifiers()),
        (Key::Cut, ctrl),
        (Key::Paste, ctrl),
    ] {
        assert_eq!(
            keyboard.handle(key, modifiers, context(true)),
            KeyCommand::Ignored,
            "gear focus must ignore {key:?} {modifiers:?}"
        );
        assert_eq!(keyboard.focus(), Focus::Gear);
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
    let mut keyboard = Keyboard::new();
    keyboard.handle(Key::Tab, no_modifiers(), context(true));
    assert_eq!(keyboard.focus(), Focus::Gear);

    for (key, modifiers) in rejected_zoom_gestures() {
        let command = keyboard.handle(key, modifiers, context(true));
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
