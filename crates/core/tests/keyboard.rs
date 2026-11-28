use std::time::Duration;

use rappel_core::{
    AppAction, Capture, ClipboardWrite, Filter, FilterMode, Focus, FocusDirection, History, Key,
    KeyCommand, KeyContext, Keyboard, Modifiers, Navigation, RecencyTime,
};

fn at(seconds: u64) -> RecencyTime {
    RecencyTime::new(Duration::from_secs(seconds))
}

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

fn history_with(texts: &[&str]) -> History {
    let mut history = History::new();
    for (index, text) in texts.iter().enumerate() {
        history.capture(Capture::new(*text, at(index as u64 + 1)));
    }
    history
}

fn filter_over(history: &History) -> Filter {
    let mut filter = Filter::new(FilterMode::Fuzzy);
    filter.set_history(history);
    filter
}

#[test]
fn up_and_down_move_the_highlight_and_clamp_without_wrapping() {
    let history = history_with(&["one", "two", "three"]);
    let mut filter = filter_over(&history);
    let mut keyboard = Keyboard::new();

    assert_eq!(filter.highlight(), Some(0));
    assert_eq!(
        keyboard.handle(Key::Up, no_modifiers(), context(true)),
        KeyCommand::Action(AppAction::MoveHighlight(Navigation::Previous))
    );
    filter.move_highlight(Navigation::Previous, 1);
    assert_eq!(filter.highlight(), Some(0), "Up clamps at the first result");

    for expected in [1, 2] {
        assert_eq!(
            keyboard.handle(Key::Down, no_modifiers(), context(true)),
            KeyCommand::Action(AppAction::MoveHighlight(Navigation::Next))
        );
        filter.move_highlight(Navigation::Next, 1);
        assert_eq!(filter.highlight(), Some(expected));
    }
    assert_eq!(
        keyboard.handle(Key::Down, no_modifiers(), context(true)),
        KeyCommand::Action(AppAction::MoveHighlight(Navigation::Next))
    );
    filter.move_highlight(Navigation::Next, 1);
    assert_eq!(
        filter.highlight(),
        Some(2),
        "Down clamps at the last result"
    );

    assert_eq!(filter.query(), "", "navigation preserves the query");
    assert_eq!(filter.results().len(), 3);
}

#[test]
fn paging_moves_one_viewport_without_rerunning_the_filter() {
    let history = history_with(&["a", "b", "c", "d", "e", "f", "g"]);
    let mut filter = filter_over(&history);
    filter.set_query(" ");
    let snapshot = |filter: &Filter| {
        filter
            .results()
            .iter()
            .map(|result| (result.text().to_owned(), result.ranges().to_vec()))
            .collect::<Vec<_>>()
    };
    let results = snapshot(&filter);
    let query = filter.query().to_string();
    let mut keyboard = Keyboard::new();

    for expected in [3, 6, 6] {
        assert_eq!(
            keyboard.handle(Key::PageDown, no_modifiers(), context(true)),
            KeyCommand::Action(AppAction::MoveHighlight(Navigation::PageDown))
        );
        filter.move_highlight(Navigation::PageDown, 3);
        assert_eq!(filter.highlight(), Some(expected));
    }
    for expected in [3, 0, 0] {
        assert_eq!(
            keyboard.handle(Key::PageUp, no_modifiers(), context(true)),
            KeyCommand::Action(AppAction::MoveHighlight(Navigation::PageUp))
        );
        filter.move_highlight(Navigation::PageUp, 3);
        assert_eq!(filter.highlight(), Some(expected));
    }

    assert_eq!(filter.query(), query);
    assert_eq!(snapshot(&filter), results);
}

#[test]
fn enter_selects_a_guarded_write_while_escape_and_ctrl_f_only_signal() {
    let history = history_with(&["alpha", "beta"]);
    let mut filter = filter_over(&history);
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

    filter.toggle_mode();
    assert_eq!(filter.mode(), FilterMode::Substring);
    assert_eq!(filter.query(), "");
    assert_eq!(filter.results().len(), 2);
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

    let history = history_with(&["alpha", "beta"]);
    let mut filter = filter_over(&history);
    filter.set_highlight(1);
    keyboard.focus_filter();
    assert_eq!(keyboard.focus(), Focus::Filter);
    assert_eq!(filter.highlight(), Some(1));
    assert_eq!(filter.query(), "");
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

    let history = history_with(&["alpha", "beta", "gamma"]);
    let mut filter = filter_over(&history);
    filter.set_highlight(2);
    assert_eq!(filter.highlight(), Some(2));
    filter.set_query("a");
    assert_eq!(
        filter.highlight(),
        Some(0),
        "a query change resets the highlight"
    );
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
    let mut history = History::new();
    history.capture(Capture::new("alpha", at(1)));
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

    // Capturable text enters history through the ordinary Capture path.
    history.capture(Capture::new("alpha", at(2)));
    let texts: Vec<&str> = history.entries().iter().map(|entry| entry.text()).collect();
    assert_eq!(texts, ["alpha"]);
    assert_eq!(history.entries()[0].recency(), at(1));

    history.capture(Capture::new("beta", at(3)));
    let texts: Vec<&str> = history.entries().iter().map(|entry| entry.text()).collect();
    assert_eq!(texts, ["beta", "alpha"]);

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
    let history = history_with(&["alpha", "beta"]);
    let mut filter = filter_over(&history);
    filter.set_query("a");
    filter.set_highlight(1);
    let query = filter.query().to_string();
    let results = filter.results().to_vec();
    let highlight = filter.highlight();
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

    assert_eq!(filter.query(), query);
    assert_eq!(filter.results(), results.as_slice());
    assert_eq!(filter.highlight(), highlight);
    assert_eq!(keyboard.focus(), Focus::Filter);
}

#[test]
fn without_a_highlighted_entry_navigation_and_selection_are_no_ops() {
    let history = History::new();
    let mut filter = filter_over(&history);
    assert!(filter.results().is_empty());
    assert_eq!(filter.highlight(), None);
    assert!(filter.highlighted().is_none());
    let context = KeyContext {
        has_highlight: filter.highlight().is_some(),
        selected_bytes: 0,
    };
    let mut keyboard = Keyboard::new();

    for key in [Key::Up, Key::Down, Key::PageUp, Key::PageDown, Key::Enter] {
        assert_eq!(
            keyboard.handle(key, no_modifiers(), context),
            KeyCommand::Ignored,
            "{key:?} must be inert with no highlighted Entry"
        );
    }
    for navigation in [
        Navigation::Previous,
        Navigation::Next,
        Navigation::PageUp,
        Navigation::PageDown,
    ] {
        filter.move_highlight(navigation, 3);
    }

    assert!(filter.results().is_empty());
    assert_eq!(filter.highlight(), None);
    assert_eq!(filter.query(), "");

    let populated = history_with(&["alpha", "beta"]);
    let filter = filter_over(&populated);
    let no_highlight = KeyContext {
        has_highlight: false,
        selected_bytes: 0,
    };
    for key in [Key::Up, Key::Down, Key::PageDown, Key::Enter] {
        assert_eq!(
            keyboard.handle(key, no_modifiers(), no_highlight),
            KeyCommand::Ignored
        );
    }
    assert_eq!(filter.highlight(), Some(0));
}
