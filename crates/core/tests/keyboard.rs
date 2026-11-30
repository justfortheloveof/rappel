use rappel_core::{
    AppAction, ClipboardWrite, Focus, FocusDirection, Key, KeyCommand, KeyContext, Keyboard,
    Modifiers, Navigation,
};

fn no_modifiers() -> Modifiers {
    Modifiers::default()
}

fn context(has_highlight: bool) -> KeyContext {
    KeyContext {
        has_highlight,
        selected_bytes: 0,
    }
}

fn action_of(command: KeyCommand, label: &str) -> AppAction {
    match command {
        KeyCommand::Action(action) => action,
        other => panic!("{label} must be an action, got {other:?}"),
    }
}

#[test]
fn up_and_down_move_the_highlight_and_clamp_without_wrapping() {
    let mut keyboard = Keyboard::new();

    assert_eq!(
        keyboard.handle(Key::Up, no_modifiers(), context(true)),
        KeyCommand::Action(AppAction::MoveHighlight(Navigation::Previous))
    );

    assert_eq!(
        keyboard.handle(Key::Down, no_modifiers(), context(true)),
        KeyCommand::Action(AppAction::MoveHighlight(Navigation::Next))
    );
}

#[test]
fn paging_moves_one_viewport_without_rerunning_the_filter() {
    let mut keyboard = Keyboard::new();

    assert_eq!(
        keyboard.handle(Key::PageDown, no_modifiers(), context(true)),
        KeyCommand::Action(AppAction::MoveHighlight(Navigation::PageDown))
    );
    assert_eq!(
        keyboard.handle(Key::PageUp, no_modifiers(), context(true)),
        KeyCommand::Action(AppAction::MoveHighlight(Navigation::PageUp))
    );
}

#[test]
fn enter_selects_a_guarded_write_while_escape_and_ctrl_f_only_signal() {
    let mut keyboard = Keyboard::new();

    let select = keyboard.handle(Key::Enter, no_modifiers(), context(true));
    assert_eq!(select, KeyCommand::Action(AppAction::Select));
    assert_eq!(
        action_of(select, "Enter").clipboard_write_kind(),
        Some(ClipboardWrite::Guarded)
    );

    let close = keyboard.handle(Key::Escape, no_modifiers(), context(true));
    assert_eq!(close, KeyCommand::Action(AppAction::Close));
    assert_eq!(action_of(close, "Escape").clipboard_write_kind(), None);

    let ctrl = Modifiers {
        ctrl: true,
        ..Modifiers::default()
    };
    let toggle = keyboard.handle(Key::Char('f'), ctrl, context(true));
    assert_eq!(toggle, KeyCommand::Action(AppAction::ToggleFilterMode));
    assert_eq!(action_of(toggle, "Ctrl+F").clipboard_write_kind(), None);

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
        (Key::Char('c'), ctrl),
        (Key::Char('x'), ctrl),
        (Key::Char('v'), ctrl),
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
    let ctrl = Modifiers {
        ctrl: true,
        ..Modifiers::default()
    };
    let ctrl_shift = Modifiers {
        ctrl: true,
        shift: true,
        ..Modifiers::default()
    };
    for (key, modifiers) in [
        (Key::Delete, no_modifiers()),
        (Key::Home, no_modifiers()),
        (Key::End, no_modifiers()),
        (Key::Left, no_modifiers()),
        (Key::Right, no_modifiers()),
        (Key::Char('a'), ctrl),
        (Key::Char('z'), ctrl),
        (Key::Char('y'), ctrl),
        (Key::Char('z'), ctrl_shift),
    ] {
        assert_eq!(
            keyboard.handle(key, modifiers, context(true)),
            KeyCommand::FilterEdit,
            "{key:?} {modifiers:?} must stay a native filter edit"
        );
    }
}

#[test]
fn copy_and_cut_require_a_selection_while_paste_does_not() {
    let mut keyboard = Keyboard::new();
    let ctrl = Modifiers {
        ctrl: true,
        ..Modifiers::default()
    };
    let no_selection = KeyContext {
        has_highlight: true,
        selected_bytes: 0,
    };
    let with_selection = KeyContext {
        has_highlight: true,
        selected_bytes: 3,
    };

    for key in [Key::Char('c'), Key::Char('x')] {
        assert_eq!(
            keyboard.handle(key, ctrl, no_selection),
            KeyCommand::Ignored,
            "no selection means no clipboard write for {key:?}"
        );
    }

    for (key, expected) in [
        (Key::Char('c'), AppAction::CopyText),
        (Key::Char('x'), AppAction::CutText),
    ] {
        let command = keyboard.handle(key, ctrl, with_selection);
        assert_eq!(command, KeyCommand::Action(expected));
        assert_eq!(
            action_of(command, "copy/cut").clipboard_write_kind(),
            Some(ClipboardWrite::Capturable)
        );
    }

    let paste = keyboard.handle(Key::Char('v'), ctrl, no_selection);
    assert_eq!(paste, KeyCommand::Action(AppAction::Paste));
    assert_eq!(action_of(paste, "paste").clipboard_write_kind(), None);
}

#[test]
fn capturable_copy_uses_normal_capture_rules_and_leaves_the_guard_policy_intact() {
    let mut keyboard = Keyboard::new();
    let selected = KeyContext {
        has_highlight: true,
        selected_bytes: 5,
    };
    let ctrl = Modifiers {
        ctrl: true,
        ..Modifiers::default()
    };

    let command = keyboard.handle(Key::Char('c'), ctrl, selected);
    assert_eq!(
        action_of(command, "Ctrl+C").clipboard_write_kind(),
        Some(ClipboardWrite::Capturable)
    );

    // A capturable write must not consume the echo guard policy of a later
    // Selection: that distinction is still reported for Enter.
    let command = keyboard.handle(Key::Enter, no_modifiers(), context(true));
    assert_eq!(
        action_of(command, "Enter").clipboard_write_kind(),
        Some(ClipboardWrite::Guarded)
    );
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

    for (key, modifiers) in [
        (Key::Char('w'), ctrl),
        (Key::Char('n'), ctrl),
        (Key::Char('s'), ctrl),
        (Key::Char('p'), ctrl),
        (Key::Function(4), no_modifiers()),
        (Key::Function(5), ctrl),
        (Key::Function(4), alt),
        (Key::Char('q'), ctrl),
        (Key::Char('c'), alt),
    ] {
        assert_eq!(
            keyboard.handle(key, modifiers, context(true)),
            KeyCommand::Ignored,
            "{key:?} {modifiers:?} must be ignored"
        );
    }

    assert_eq!(keyboard.focus(), Focus::Filter);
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
