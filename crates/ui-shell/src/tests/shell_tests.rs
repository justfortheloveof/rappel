//! The shell's behaviour tests.

use super::*;

use std::sync::Arc;

use eframe::egui::{RawInput, Vec2, ViewportId, vec2};

use rappel_core::{
    Bundle, CapturedContent, ContentFingerprint, EntryId, FormatRole, Kind, Representation,
    RestoreOutcome, SettingsStore, SizeBudget,
};

const PANES_LEFT: f32 = 16.0;
const PANES_WIDTH: f32 = 768.0;
const PRIMARY_WORK_AREA: WorkArea = WorkArea {
    left: 0.0,
    top: 0.0,
    right: 1920.0,
    bottom: 1032.0,
};

fn ctrl_k() -> Keybind {
    Keybind::new(
        KeybindModifiers {
            ctrl: true,
            ..KeybindModifiers::default()
        },
        KeybindKey::KeyK,
    )
}

#[test]
fn selection_stages_one_write_and_an_accepted_outcome_promotes_once() {
    let mut shell = shell_with_two_entries();
    shell.picker.highlight_rank(1);

    press_enter(&mut shell);

    assert_selection_staged_once(&mut shell, "alpha");
    assert_eq!(result_texts(&shell), ["beta", "alpha"]);

    let ctx = deliver_restore_outcome(&mut shell, RestoreOutcome::Accepted);

    assert_eq!(result_texts(&shell), ["alpha", "beta"]);
    assert_hidden_once(&mut shell, &ctx);
    assert!(shell.take_pending_write().is_none());

    let second = deliver_restore_outcome(&mut shell, RestoreOutcome::Accepted);
    assert_eq!(hidden_commands(&second), 0);
    assert_eq!(shell.take_pending_visibility(), None);
}

#[test]
fn selection_is_inert_without_a_highlight() {
    let mut shell = settled_shell();
    press_enter(&mut shell);
    assert!(shell.take_pending_write().is_none());
    assert!(shell.picker.highlighted().is_none());
    assert!(!shell.is_hidden());
}

#[test]
fn a_capture_while_open_keeps_the_highlight_on_its_entry() {
    let mut shell = shell_with_two_entries();
    shell.picker.highlight_rank(1);

    shell.picker.capture(Capture::new(
        "gamma",
        RecencyTime::new(Duration::from_secs(3)),
    ));

    assert_eq!(shell.picker.highlight(), Some(2));
    assert_eq!(shell.picker.highlighted().unwrap().display_text(), "alpha");
}

#[test]
fn after_a_selection_every_result_shows_its_own_entry() {
    let mut shell = shell_with_two_entries();
    shell.picker.highlight_rank(1);

    press_enter(&mut shell);
    deliver_restore_outcome(&mut shell, RestoreOutcome::Accepted);

    assert_eq!(result_texts(&shell), ["alpha", "beta"]);
    for result in shell.picker.results() {
        assert_eq!(result.entry().display_text(), result.display_text());
    }
}

#[test]
fn a_close_action_hides_at_once_and_a_second_close_sends_nothing() {
    let mut shell = settled_shell();
    let ctx = eframe::egui::Context::default();
    assert!(!shell.is_hidden());

    shell.apply_action(&ctx, AppAction::Close);

    assert!(shell.is_hidden());
    assert_eq!(hidden_commands(&ctx), 1);

    shell.apply_action(&ctx, AppAction::Close);

    assert_eq!(hidden_commands(&ctx), 1);
}

/// The queued `Visible(false)` viewport commands, for assertions.
fn hidden_commands(ctx: &eframe::egui::Context) -> usize {
    ctx.viewport(|viewport| {
        viewport
            .commands
            .iter()
            .filter(|command| matches!(command, eframe::egui::ViewportCommand::Visible(false)))
            .count()
    })
}

#[test]
fn a_double_click_selection_hides_only_after_an_accepted_restore() {
    let mut shell = shell_with_two_entries();
    shell.picker.highlight_rank(0);
    let ctx = eframe::egui::Context::default();

    shell.handle_pane_event(&ctx, PaneEvent::EntryDoubleClicked(0));

    assert!(!shell.is_hidden());
    assert_eq!(hidden_commands(&ctx), 0);
    assert_eq!(shell.take_pending_visibility(), None);
    assert_selection_staged_once(&mut shell, "beta");

    shell.logic(
        &ctx,
        FrameEvents {
            restore_outcomes: vec![RestoreOutcome::Accepted],
            ..Default::default()
        },
    );

    assert_hidden_once(&mut shell, &ctx);

    // The hide reached the visibility state in the same frame, so the
    // next frame's keybind summons instead of closing again.
    shell.logic(
        &ctx,
        FrameEvents {
            keybind_pressed: true,
            ..Default::default()
        },
    );

    assert!(!shell.is_hidden());
}

/// Pushes one key press into `ctx`, as the window receives it.
fn press_key_in(ctx: &eframe::egui::Context, key: eframe::egui::Key) {
    push_key_event(ctx, key, None, Modifiers::NONE, None);
}

/// Pushes one key press and optional companion text into `ctx`.
fn push_key_event(
    ctx: &eframe::egui::Context,
    key: eframe::egui::Key,
    physical_key: Option<eframe::egui::Key>,
    modifiers: Modifiers,
    companion: Option<&str>,
) {
    ctx.input_mut(|input| {
        input.events.push(Event::Key {
            key,
            physical_key,
            pressed: true,
            repeat: false,
            modifiers,
        });
        if let Some(text) = companion {
            input.events.push(Event::Text(text.to_owned()));
        }
    });
}

/// Pushes one exact Ctrl-only zoom key press and its companion text into `ctx`.
fn push_zoom_key(ctx: &eframe::egui::Context, key: eframe::egui::Key) {
    let companion = match key {
        eframe::egui::Key::Equals => "=",
        eframe::egui::Key::Minus => "-",
        eframe::egui::Key::Num0 => "0",
        other => panic!("not a zoom key: {other:?}"),
    };
    push_key_event(ctx, key, None, Modifiers::CTRL, Some(companion));
}

/// Moves core focus to the gear through the same Tab press the window uses.
fn focus_gear(shell: &mut UiShell) {
    shell.keyboard.handle(
        rappel_core::Key::Tab,
        rappel_core::Modifiers::default(),
        rappel_core::KeyContext {
            has_highlight: true,
        },
    );
    assert_eq!(shell.keyboard.focus(), Focus::Gear);
}

/// Feeds one Enter press into the next `logic` pass, as the window receives it.
fn press_enter(shell: &mut UiShell) {
    press_key(shell, eframe::egui::Key::Enter);
}

/// Feeds one key press into the next `logic` pass, as the window receives it.
fn press_key(shell: &mut UiShell, key: eframe::egui::Key) {
    let ctx = eframe::egui::Context::default();
    press_key_in(&ctx, key);
    shell.logic(&ctx, FrameEvents::default());
}

/// Delivers one Restore outcome through a frame and returns its context, so
/// the frame's visibility commands can be inspected.
fn deliver_restore_outcome(shell: &mut UiShell, outcome: RestoreOutcome) -> eframe::egui::Context {
    let ctx = eframe::egui::Context::default();
    shell.logic(
        &ctx,
        FrameEvents {
            restore_outcomes: vec![outcome],
            ..Default::default()
        },
    );
    ctx
}

/// Asserts that a staged write is the plain text `text` with no Bundle.
fn assert_staged_text(content: &CapturedContent, text: &str) {
    assert_eq!(content.display_text(), text);
    assert_eq!(content.kind(), Kind::Text);
    assert!(content.bundle().is_empty());
}

/// Asserts that selection staged exactly one write of `text` and left the
/// window shown with no visibility command.
fn assert_selection_staged_once(shell: &mut UiShell, text: &str) {
    assert!(!shell.is_hidden());
    assert_eq!(shell.take_pending_visibility(), None);
    let write = shell
        .take_pending_write()
        .expect("selection stages a write");
    assert_staged_text(&write, text);
    assert!(shell.take_pending_write().is_none());
}

/// Asserts the window hid with exactly one hide transition and command.
fn assert_hidden_once(shell: &mut UiShell, ctx: &eframe::egui::Context) {
    assert!(shell.is_hidden());
    assert_eq!(hidden_commands(ctx), 1);
    assert_eq!(
        shell.take_pending_visibility(),
        Some(VisibilityCommand::Hide)
    );
    assert_eq!(shell.take_pending_visibility(), None);
}

/// Asserts that choosing `chosen` staged it without clearing or promoting,
/// then after an accepted Restore emptied the query and left the whole
/// History with the chosen entry first and highlighted.
fn assert_selection_cleared_the_query(shell: &mut UiShell, chosen: &str) {
    let write = shell
        .take_pending_write()
        .expect("selection stages a write");
    assert_staged_text(&write, chosen);
    assert_eq!(shell.query, "a");
    assert_eq!(result_texts(shell), ["alpha", "beta"]);
    assert_eq!(shell.picker.highlight(), Some(1));
    assert_eq!(shell.picker.highlighted().unwrap().display_text(), chosen);
    assert!(!shell.is_hidden());

    let ctx = deliver_restore_outcome(shell, RestoreOutcome::Accepted);

    assert_eq!(shell.query, "");
    assert_eq!(result_texts(shell), [chosen, "zed", "alpha"]);
    assert_eq!(shell.picker.highlight(), Some(0));
    assert_eq!(shell.picker.highlighted().unwrap().display_text(), chosen);
    assert_hidden_once(shell, &ctx);
    assert!(shell.take_pending_write().is_none());
}

#[test]
fn enter_clears_the_query_after_the_restore_is_accepted() {
    let mut shell = shell_filtered_by_a();
    shell.picker.highlight_rank(1);

    press_enter(&mut shell);

    assert_selection_cleared_the_query(&mut shell, "beta");
}

#[test]
fn a_double_click_selection_clears_the_query_after_the_restore_is_accepted() {
    let mut shell = shell_filtered_by_a();
    let ctx = eframe::egui::Context::default();

    shell.handle_pane_event(&ctx, PaneEvent::EntryDoubleClicked(1));

    assert_selection_cleared_the_query(&mut shell, "beta");
}

#[test]
fn enter_with_no_highlight_keeps_the_query() {
    let mut shell = shell_filtered_by_a();
    shell.query = "zzz".to_owned();

    press_enter(&mut shell);

    assert!(shell.take_pending_write().is_none());
    assert_eq!(shell.query, "zzz");
    assert!(result_texts(&shell).is_empty());
    assert_eq!(shell.picker.highlight(), None);
    assert!(!shell.is_hidden());
}

#[test]
fn enter_on_a_view_only_entry_keeps_the_window_the_query_and_the_highlight() {
    let mut shell = shell_filtered_by_a_with_a_view_only_entry();
    let rank = view_only_rank(&shell);
    shell.picker.highlight_rank(rank);
    let view_only = shell.picker.highlighted().unwrap().id();

    press_enter(&mut shell);

    assert_selection_refused(&mut shell, rank, view_only, "a");
    let ctx = deliver_restore_outcome(&mut shell, RestoreOutcome::Accepted);
    assert_eq!(hidden_commands(&ctx), 0);
    assert_selection_refused(&mut shell, rank, view_only, "a");
}

#[test]
fn a_double_click_on_a_view_only_entry_keeps_the_window_the_query_and_the_highlight() {
    let mut shell = shell_filtered_by_a_with_a_view_only_entry();
    let rank = view_only_rank(&shell);
    let view_only = shell.picker.result_at(rank).unwrap().id();
    let ctx = eframe::egui::Context::default();

    shell.handle_pane_event(&ctx, PaneEvent::EntryDoubleClicked(rank));

    assert_eq!(hidden_commands(&ctx), 0);
    assert_selection_refused(&mut shell, rank, view_only, "a");
}

#[test]
fn a_restorable_entry_stages_one_write_and_hides_only_after_acceptance_on_enter_and_double_click() {
    let mut by_enter = shell_with_a_view_only_entry();
    press_enter(&mut by_enter);
    assert_selection_staged_once(&mut by_enter, "alpha");
    let ctx = deliver_restore_outcome(&mut by_enter, RestoreOutcome::Accepted);
    assert_hidden_once(&mut by_enter, &ctx);

    let mut by_double_click = shell_with_a_view_only_entry();
    let ctx = eframe::egui::Context::default();
    by_double_click.handle_pane_event(&ctx, PaneEvent::EntryDoubleClicked(0));
    assert_eq!(hidden_commands(&ctx), 0);
    assert_selection_staged_once(&mut by_double_click, "alpha");

    by_double_click.logic(
        &ctx,
        FrameEvents {
            restore_outcomes: vec![RestoreOutcome::Accepted],
            ..Default::default()
        },
    );
    assert_hidden_once(&mut by_double_click, &ctx);
}

#[test]
fn a_view_only_refusal_keeps_the_query_under_both_choices() {
    for choice in [ClearFilterField::Always, ClearFilterField::OnSelection] {
        let mut shell = shell_filtered_by_a_with_a_view_only_entry_under(choice);
        assert_eq!(
            shell.picker.clears_query_on_close(),
            choice == ClearFilterField::Always,
            "{choice:?} did not reach the Picker"
        );
        let rank = view_only_rank(&shell);
        shell.picker.highlight_rank(rank);
        let view_only = shell.picker.highlighted().unwrap().id();

        press_enter(&mut shell);

        assert_eq!(shell.query, "a", "{choice:?} cleared the field");
        assert_selection_refused(&mut shell, rank, view_only, "a");
    }
}

#[test]
fn moving_the_highlight_onto_a_view_only_entry_works_and_only_selection_is_refused() {
    let mut shell = shell_with_a_view_only_entry();
    assert_eq!(shell.picker.highlight(), Some(0));
    let view_only = shell.picker.result_at(1).unwrap().id();
    assert!(!shell.picker.result_at(1).unwrap().entry().is_restorable());

    press_key(&mut shell, eframe::egui::Key::ArrowDown);

    assert_eq!(shell.picker.highlight(), Some(1));
    assert_eq!(shell.picker.highlighted().unwrap().id(), view_only);
    assert_eq!(
        shell.picker.highlighted().unwrap().display_text(),
        "scanned page"
    );

    press_enter(&mut shell);

    assert_selection_refused(&mut shell, 1, view_only, "");
}

/// Asserts the selection was refused: the window stays shown, the query and
/// highlight are untouched, and nothing is staged for the OS adapter.
fn assert_selection_refused(shell: &mut UiShell, rank: usize, id: EntryId, query: &str) {
    assert!(!shell.is_hidden());
    assert!(shell.take_pending_visibility().is_none());
    assert_eq!(shell.query, query);
    assert_eq!(shell.picker.highlight(), Some(rank));
    assert_eq!(shell.picker.highlighted().unwrap().id(), id);
    assert!(shell.take_pending_write().is_none());
}

#[test]
fn selection_stages_a_write_without_hiding_clearing_or_promoting() {
    let mut shell = shell_filtered_by_a();
    shell.picker.highlight_rank(1);
    let ctx = eframe::egui::Context::default();
    press_key_in(&ctx, eframe::egui::Key::Enter);

    shell.logic(&ctx, FrameEvents::default());

    assert!(!shell.is_hidden());
    assert_eq!(hidden_commands(&ctx), 0);
    assert_eq!(shell.take_pending_visibility(), None);
    assert_eq!(shell.query, "a");
    assert_eq!(result_texts(&shell), ["alpha", "beta"]);
    assert_eq!(shell.picker.highlight(), Some(1));
    assert_eq!(shell.picker.highlighted().unwrap().display_text(), "beta");
    assert_selection_staged_once(&mut shell, "beta");
}

#[test]
fn repeated_selection_while_a_restore_is_pending_is_inert() {
    let mut shell = shell_filtered_by_a();
    shell.picker.highlight_rank(1);
    press_enter(&mut shell);
    let write = shell
        .take_pending_write()
        .expect("the first selection stages a write");
    assert_staged_text(&write, "beta");

    press_enter(&mut shell);
    let ctx = eframe::egui::Context::default();
    shell.handle_pane_event(&ctx, PaneEvent::EntryDoubleClicked(0));

    assert!(!shell.is_hidden());
    assert_eq!(hidden_commands(&ctx), 0);
    assert_eq!(shell.take_pending_visibility(), None);
    assert_eq!(shell.query, "a");
    assert_eq!(result_texts(&shell), ["alpha", "beta"]);
    assert_eq!(shell.picker.highlight(), Some(1));
    assert_eq!(shell.picker.highlighted().unwrap().display_text(), "beta");
    assert!(shell.take_pending_write().is_none());

    let ctx = deliver_restore_outcome(&mut shell, RestoreOutcome::Accepted);
    assert_eq!(result_texts(&shell), ["beta", "zed", "alpha"]);
    assert_eq!(shell.picker.highlighted().unwrap().display_text(), "beta");
    assert_hidden_once(&mut shell, &ctx);
}

#[test]
fn outcomes_without_a_pending_selection_are_ignored() {
    for outcome in [RestoreOutcome::Accepted, RestoreOutcome::Rejected] {
        let mut shell = shell_filtered_by_a();
        let ctx = deliver_restore_outcome(&mut shell, outcome);

        assert!(!shell.is_hidden());
        assert_eq!(hidden_commands(&ctx), 0);
        assert_eq!(shell.take_pending_visibility(), None);
        assert_eq!(shell.query, "a");
        assert_eq!(result_texts(&shell), ["alpha", "beta"]);
        assert_eq!(shell.picker.highlight(), Some(0));
        assert_eq!(shell.picker.highlighted().unwrap().display_text(), "alpha");
        assert!(shell.take_pending_write().is_none());
    }
}

#[test]
fn an_accepted_outcome_promotes_clears_refilters_and_hides_once() {
    let mut shell = shell_filtered_by_a();
    shell.picker.highlight_rank(1);
    let selected = shell.picker.highlighted().unwrap().id();
    press_enter(&mut shell);
    let write = shell
        .take_pending_write()
        .expect("selection stages a write");
    assert_staged_text(&write, "beta");

    let ctx = deliver_restore_outcome(&mut shell, RestoreOutcome::Accepted);

    assert_eq!(shell.query, "");
    assert_eq!(result_texts(&shell), ["beta", "zed", "alpha"]);
    assert_eq!(shell.picker.highlight(), Some(0));
    assert_eq!(shell.picker.highlighted().unwrap().id(), selected);
    assert_eq!(shell.picker.highlighted().unwrap().display_text(), "beta");
    assert_hidden_once(&mut shell, &ctx);
    assert!(shell.take_pending_write().is_none());
}

#[test]
fn a_rejected_outcome_clears_pending_and_preserves_state_for_retry() {
    let mut shell = shell_filtered_by_a();
    shell.picker.highlight_rank(1);
    let selected = shell.picker.highlighted().unwrap().id();
    press_enter(&mut shell);
    let write = shell
        .take_pending_write()
        .expect("selection stages a write");
    assert_staged_text(&write, "beta");

    let ctx = deliver_restore_outcome(&mut shell, RestoreOutcome::Rejected);

    assert!(!shell.is_hidden());
    assert_eq!(hidden_commands(&ctx), 0);
    assert_eq!(shell.take_pending_visibility(), None);
    assert_eq!(shell.query, "a");
    assert_eq!(result_texts(&shell), ["alpha", "beta"]);
    assert_eq!(shell.picker.highlight(), Some(1));
    assert_eq!(shell.picker.highlighted().unwrap().id(), selected);
    assert!(shell.take_pending_write().is_none());

    press_enter(&mut shell);
    assert_selection_staged_once(&mut shell, "beta");
    let ctx = deliver_restore_outcome(&mut shell, RestoreOutcome::Accepted);
    assert_eq!(shell.query, "");
    assert_eq!(result_texts(&shell), ["beta", "zed", "alpha"]);
    assert_eq!(shell.picker.highlighted().unwrap().id(), selected);
    assert_hidden_once(&mut shell, &ctx);
}

#[test]
fn a_rejected_outcome_clears_an_unconsumed_pending_write() {
    let mut shell = shell_filtered_by_a();
    shell.picker.highlight_rank(1);
    press_enter(&mut shell);
    let write = shell
        .take_pending_write()
        .expect("selection stages a write");
    assert_staged_text(&write, "beta");

    deliver_restore_outcome(&mut shell, RestoreOutcome::Rejected);
    press_enter(&mut shell);

    deliver_restore_outcome(&mut shell, RestoreOutcome::Rejected);

    assert!(shell.take_pending_write().is_none());
    assert_eq!(shell.query, "a");
    assert_eq!(result_texts(&shell), ["alpha", "beta"]);
    assert!(!shell.is_hidden());
}

#[test]
fn a_same_frame_capture_after_an_accepted_outcome_stays_newest() {
    let mut shell = shell_filtered_by_a();
    shell.picker.highlight_rank(1);
    press_enter(&mut shell);
    let write = shell
        .take_pending_write()
        .expect("selection stages a write");
    assert_staged_text(&write, "beta");
    let ctx = eframe::egui::Context::default();

    shell.logic(
        &ctx,
        FrameEvents {
            restore_outcomes: vec![RestoreOutcome::Accepted],
            captures: vec![CapturedContent::text("gamma")],
            ..Default::default()
        },
    );

    assert_eq!(shell.query, "");
    assert_eq!(result_texts(&shell), ["gamma", "beta", "zed", "alpha"]);
    assert_eq!(shell.picker.result_at(0).unwrap().display_text(), "gamma");
    assert_hidden_once(&mut shell, &ctx);
}

#[test]
fn manual_hide_while_pending_then_accepted_promotes_in_background_without_another_hide() {
    for choice in [ClearFilterField::Always, ClearFilterField::OnSelection] {
        for by_escape in [true, false] {
            let (mut shell, selected) = manually_hide_a_pending_selection(choice, by_escape);

            let accept_ctx = eframe::egui::Context::default();
            shell.logic(
                &accept_ctx,
                FrameEvents {
                    restore_outcomes: vec![RestoreOutcome::Accepted],
                    ..Default::default()
                },
            );

            assert!(shell.is_hidden());
            assert_eq!(hidden_commands(&accept_ctx), 0);
            assert_eq!(shell.take_pending_visibility(), None);
            assert!(
                viewport_commands(&accept_ctx)
                    .iter()
                    .all(|command| !matches!(command, ViewportCommand::Visible(true)))
            );
            assert_eq!(shell.query, "");
            assert_eq!(result_texts(&shell), ["beta", "zed", "alpha"]);
            assert_eq!(shell.picker.highlight(), Some(0));
            assert_eq!(shell.picker.highlighted().unwrap().id(), selected);
        }
    }
}

#[test]
fn manual_hide_while_pending_then_rejected_leaves_history_hidden_and_unchanged() {
    for choice in [ClearFilterField::Always, ClearFilterField::OnSelection] {
        for by_escape in [true, false] {
            let (mut shell, selected) = manually_hide_a_pending_selection(choice, by_escape);

            let reject_ctx = eframe::egui::Context::default();
            shell.logic(
                &reject_ctx,
                FrameEvents {
                    restore_outcomes: vec![RestoreOutcome::Rejected],
                    ..Default::default()
                },
            );

            assert!(shell.is_hidden());
            assert_eq!(hidden_commands(&reject_ctx), 0);
            assert_eq!(shell.take_pending_visibility(), None);
            assert!(
                viewport_commands(&reject_ctx)
                    .iter()
                    .all(|command| !matches!(command, ViewportCommand::Visible(true)))
            );
            match choice {
                ClearFilterField::Always => {
                    assert_eq!(shell.query, "", "{choice:?} {by_escape}");
                    assert_eq!(result_texts(&shell), ["zed", "beta", "alpha"]);
                    assert_eq!(shell.picker.highlight(), Some(0));
                    assert_eq!(shell.picker.highlighted().unwrap().display_text(), "zed");
                }
                ClearFilterField::OnSelection => {
                    assert_eq!(shell.query, "a", "{choice:?} {by_escape}");
                    assert_eq!(result_texts(&shell), ["alpha", "beta"]);
                    assert_eq!(shell.picker.highlight(), Some(1));
                    assert_eq!(shell.picker.highlighted().unwrap().id(), selected);
                }
            }
            assert!(shell.take_pending_write().is_none());

            let highlighted = shell
                .picker
                .highlighted()
                .expect("a highlighted entry")
                .display_text()
                .to_owned();
            let ctx = eframe::egui::Context::default();
            press_key_in(&ctx, eframe::egui::Key::Enter);
            shell.logic(&ctx, FrameEvents::default());

            assert!(shell.is_hidden());
            assert_eq!(hidden_commands(&ctx), 0);
            assert_eq!(shell.take_pending_visibility(), None);
            assert!(
                viewport_commands(&ctx)
                    .iter()
                    .all(|command| !matches!(command, ViewportCommand::Visible(true)))
            );
            let write = shell
                .take_pending_write()
                .expect("a fresh selection stages a write while hidden");
            assert_staged_text(&write, &highlighted);
            assert!(shell.take_pending_write().is_none());
        }
    }
}

#[test]
fn captures_navigation_and_filtering_remain_available_while_a_restore_is_pending() {
    let mut shell = shell_with_two_entries();
    shell.picker.highlight_rank(1);
    let selected = shell.picker.highlighted().unwrap().id();
    press_enter(&mut shell);
    let write = shell
        .take_pending_write()
        .expect("selection stages a write");
    assert_staged_text(&write, "alpha");

    press_key(&mut shell, eframe::egui::Key::ArrowUp);
    assert_eq!(shell.picker.highlight(), Some(0));
    press_key(&mut shell, eframe::egui::Key::ArrowDown);
    assert_eq!(shell.picker.highlight(), Some(1));
    assert_eq!(shell.picker.highlighted().unwrap().id(), selected);

    shell.logic(
        &eframe::egui::Context::default(),
        FrameEvents {
            captures: vec![CapturedContent::text("delta")],
            ..Default::default()
        },
    );
    assert_eq!(result_texts(&shell), ["delta", "beta", "alpha"]);
    assert_eq!(shell.picker.highlighted().unwrap().id(), selected);
    assert!(shell.take_pending_write().is_none());

    let ctx = super::harness::frame_context();
    shell.logic(&ctx, FrameEvents::default());
    super::harness::render_frame(&mut shell, &ctx, Vec::new());
    super::harness::render_frame(&mut shell, &ctx, vec![Event::Text("d".to_owned())]);
    shell.logic(&ctx, FrameEvents::default());
    assert_eq!(shell.query, "d");
    assert_eq!(result_texts(&shell), ["delta"]);
    assert!(shell.take_pending_write().is_none());

    let ctx = deliver_restore_outcome(&mut shell, RestoreOutcome::Accepted);
    assert_eq!(shell.query, "");
    assert_eq!(result_texts(&shell), ["alpha", "delta", "beta"]);
    assert_eq!(shell.picker.highlighted().unwrap().id(), selected);
    assert_hidden_once(&mut shell, &ctx);
}

#[test]
fn accepted_outcome_reinserts_a_pending_entry_evicted_by_a_capture_and_hides_once() {
    let mut shell = shell_with_settings(Settings {
        max_entries: 2,
        filter_mode: FilterMode::Substring,
        ..Settings::default()
    });
    shell.logic(
        &eframe::egui::Context::default(),
        FrameEvents {
            captures: vec![
                CapturedContent::text("alpha"),
                CapturedContent::text("gamma"),
            ],
            ..Default::default()
        },
    );
    shell.query = "a".to_owned();
    shell.picker.set_query("a");
    shell.picker.highlight_rank(1);
    let selected = shell.picker.highlighted().unwrap().id();
    press_enter(&mut shell);
    assert_selection_staged_once(&mut shell, "alpha");
    assert_eq!(shell.query, "a");
    assert_eq!(result_texts(&shell), ["gamma", "alpha"]);

    shell.logic(
        &eframe::egui::Context::default(),
        FrameEvents {
            captures: vec![CapturedContent::text("beta")],
            ..Default::default()
        },
    );
    assert_eq!(shell.query, "a");
    assert_eq!(result_texts(&shell), ["beta", "gamma"]);
    assert_eq!(shell.picker.highlight(), Some(0));
    assert_eq!(shell.picker.highlighted().unwrap().display_text(), "beta");
    assert!(shell.take_pending_write().is_none());

    let ctx = deliver_restore_outcome(&mut shell, RestoreOutcome::Accepted);

    assert_eq!(shell.query, "");
    assert_eq!(result_texts(&shell), ["alpha", "beta"]);
    assert_eq!(shell.picker.highlight(), Some(0));
    assert_eq!(shell.picker.highlighted().unwrap().id(), selected);
    assert_hidden_once(&mut shell, &ctx);
    assert!(shell.take_pending_write().is_none());
}

#[test]
fn accepted_outcome_reinserts_a_pending_entry_evicted_by_the_byte_limit_and_hides_once() {
    let mut shell = shell_with_settings(Settings {
        size_budget: SizeBudget::new(10),
        filter_mode: FilterMode::Substring,
        ..Settings::default()
    });
    shell.logic(
        &eframe::egui::Context::default(),
        FrameEvents {
            captures: vec![
                CapturedContent::text("alpha"),
                CapturedContent::text("gamma"),
            ],
            ..Default::default()
        },
    );
    shell.query = "a".to_owned();
    shell.picker.set_query("a");
    shell.picker.highlight_rank(1);
    let selected = shell.picker.highlighted().unwrap().id();
    press_enter(&mut shell);
    assert_selection_staged_once(&mut shell, "alpha");
    assert_eq!(shell.query, "a");
    assert_eq!(result_texts(&shell), ["gamma", "alpha"]);

    shell.logic(
        &eframe::egui::Context::default(),
        FrameEvents {
            captures: vec![CapturedContent::text("beta")],
            ..Default::default()
        },
    );
    assert_eq!(shell.query, "a");
    assert_eq!(result_texts(&shell), ["beta", "gamma"]);
    assert_eq!(shell.picker.highlight(), Some(0));
    assert_eq!(shell.picker.highlighted().unwrap().display_text(), "beta");
    assert!(shell.take_pending_write().is_none());

    let ctx = deliver_restore_outcome(&mut shell, RestoreOutcome::Accepted);

    assert_eq!(shell.query, "");
    assert_eq!(result_texts(&shell), ["alpha", "beta"]);
    assert_eq!(shell.picker.highlight(), Some(0));
    assert_eq!(shell.picker.highlighted().unwrap().id(), selected);
    assert_hidden_once(&mut shell, &ctx);
    assert!(shell.take_pending_write().is_none());
}

#[test]
fn rejected_outcome_after_a_capture_evicts_the_pending_entry_does_not_resurrect_it() {
    let mut shell = shell_with_settings(Settings {
        max_entries: 2,
        filter_mode: FilterMode::Substring,
        ..Settings::default()
    });
    shell.logic(
        &eframe::egui::Context::default(),
        FrameEvents {
            captures: vec![
                CapturedContent::text("alpha"),
                CapturedContent::text("gamma"),
            ],
            ..Default::default()
        },
    );
    shell.query = "a".to_owned();
    shell.picker.set_query("a");
    shell.picker.highlight_rank(1);
    let selected = shell.picker.highlighted().unwrap().id();
    press_enter(&mut shell);
    assert_selection_staged_once(&mut shell, "alpha");

    shell.logic(
        &eframe::egui::Context::default(),
        FrameEvents {
            captures: vec![CapturedContent::text("beta")],
            ..Default::default()
        },
    );
    assert_eq!(result_texts(&shell), ["beta", "gamma"]);
    let before_recencies: Vec<_> = shell
        .picker
        .results()
        .map(|result| result.entry().recency())
        .collect();

    let ctx = deliver_restore_outcome(&mut shell, RestoreOutcome::Rejected);

    assert!(!shell.is_hidden());
    assert_eq!(hidden_commands(&ctx), 0);
    assert_eq!(shell.take_pending_visibility(), None);
    assert_eq!(shell.query, "a");
    assert_eq!(result_texts(&shell), ["beta", "gamma"]);
    assert_eq!(shell.picker.highlight(), Some(0));
    assert_eq!(shell.picker.highlighted().unwrap().display_text(), "beta");
    assert_ne!(shell.picker.highlighted().unwrap().id(), selected);
    let after_recencies: Vec<_> = shell
        .picker
        .results()
        .map(|result| result.entry().recency())
        .collect();
    assert_eq!(after_recencies, before_recencies);
    assert!(shell.take_pending_write().is_none());

    press_enter(&mut shell);
    assert_selection_staged_once(&mut shell, "beta");
    let ctx = deliver_restore_outcome(&mut shell, RestoreOutcome::Accepted);
    assert_eq!(shell.query, "");
    assert_eq!(result_texts(&shell), ["beta", "gamma"]);
    assert_hidden_once(&mut shell, &ctx);
}

#[test]
fn escape_in_the_normal_view_hides_at_once_and_a_second_escape_sends_nothing() {
    let mut shell = settled_shell();
    let ctx = eframe::egui::Context::default();

    shell.handle_escape(&ctx);

    assert!(shell.is_hidden());
    assert_eq!(hidden_commands(&ctx), 1);

    shell.handle_escape(&ctx);

    assert_eq!(hidden_commands(&ctx), 1);
}

#[test]
fn a_keybind_while_the_normal_view_is_shown_hides_with_one_command() {
    let mut shell = shell_with_two_entries();
    let ctx = eframe::egui::Context::default();

    shell.logic(
        &ctx,
        FrameEvents {
            keybind_pressed: true,
            ..Default::default()
        },
    );

    assert!(shell.is_hidden());
    assert_eq!(hidden_commands(&ctx), 1);
}

#[test]
fn a_focus_loss_hides_with_one_command_and_later_hides_send_nothing() {
    let mut shell = shell_with_two_entries();
    let ctx = eframe::egui::Context::default();

    shell.logic(
        &ctx,
        FrameEvents {
            focus_lost: true,
            ..Default::default()
        },
    );

    assert!(shell.is_hidden());
    assert_eq!(hidden_commands(&ctx), 1);

    shell.logic(
        &ctx,
        FrameEvents {
            focus_lost: true,
            ..Default::default()
        },
    );
    shell.apply_action(&ctx, AppAction::Close);
    shell.handle_escape(&ctx);

    assert_eq!(hidden_commands(&ctx), 1);
}

#[test]
fn open_settings_clears_preview() {
    use image::{ExtendedColorType, ImageEncoder};

    let mut shell = settled_shell();
    let mut png = Vec::new();
    image::codecs::png::PngEncoder::new(&mut png)
        .write_image(&[255, 0, 0, 255], 1, 1, ExtendedColorType::Rgba8)
        .expect("PNG fixture encodes");
    let content = CapturedContent::new(
        "Image",
        Kind::Image,
        Bundle::new(vec![Representation::with_role(
            0,
            "PNG",
            Some(png.len() as u64),
            Some(Arc::from(png)),
            FormatRole::Content,
        )]),
        None,
        ContentFingerprint::of_display_text("Image"),
    );
    shell.picker.capture(Capture::from_content(
        content,
        RecencyTime::new(Duration::from_secs(1)),
    ));
    let ctx = super::harness::frame_context();
    super::harness::render_frame(&mut shell, &ctx, Vec::new());

    assert!(matches!(
        shell.image_preview.display(),
        Some(crate::image_preview::PreviewDisplay::Image(_))
    ));

    shell.open_settings();

    assert!(shell.image_preview.display().is_none());
}

#[test]
fn a_focus_loss_while_settings_is_open_hides_and_leaves_settings_open() {
    let mut shell = shell_with_two_entries();
    let ctx = eframe::egui::Context::default();
    shell.open_settings();

    shell.logic(
        &ctx,
        FrameEvents {
            focus_lost: true,
            ..Default::default()
        },
    );

    assert!(shell.is_hidden());
    assert!(shell.settings_open());
    assert_eq!(hidden_commands(&ctx), 1);
}

#[test]
fn a_focus_loss_in_settings_empties_the_field_once_always_is_saved() {
    let mut shell = shell_filtered_by_a();
    let ctx = eframe::egui::Context::default();
    shell.open_settings();
    shell.handle_settings_event(
        &ctx,
        SettingsEvent::ClearFilterField(ClearFilterField::Always),
        PANES_WIDTH,
    );

    shell.logic(
        &ctx,
        FrameEvents {
            focus_lost: true,
            ..Default::default()
        },
    );

    assert!(shell.is_hidden());
    assert!(shell.settings_open());
    assert_field_cleared(&shell);
}

#[test]
fn a_focus_loss_in_settings_empties_the_field_when_always_was_saved_before() {
    let mut shell = shell_filtered_by_a_under(ClearFilterField::Always);
    shell.open_settings();

    shell.logic(
        &eframe::egui::Context::default(),
        FrameEvents {
            focus_lost: true,
            ..Default::default()
        },
    );

    assert!(shell.is_hidden());
    assert!(shell.settings_open());
    assert_field_cleared(&shell);
}

#[test]
fn escape_in_the_normal_view_empties_the_field_under_always() {
    let mut shell = shell_filtered_by_a_under(ClearFilterField::Always);

    press_key(&mut shell, eframe::egui::Key::Escape);

    assert!(shell.is_hidden());
    assert_field_cleared(&shell);
}

#[test]
fn escape_in_the_normal_view_keeps_the_field_under_on_selection() {
    let mut shell = shell_filtered_by_a_under(ClearFilterField::OnSelection);
    shell.picker.highlight_rank(1);

    press_key(&mut shell, eframe::egui::Key::Escape);

    assert!(shell.is_hidden());
    assert_field_kept(&shell, ClearFilterField::OnSelection);
}

#[test]
fn a_focus_loss_empties_the_field_under_always() {
    let mut shell = shell_filtered_by_a_under(ClearFilterField::Always);

    shell.logic(
        &eframe::egui::Context::default(),
        FrameEvents {
            focus_lost: true,
            ..Default::default()
        },
    );

    assert!(shell.is_hidden());
    assert_field_cleared(&shell);
}

#[test]
fn a_focus_loss_keeps_the_field_under_on_selection() {
    let mut shell = shell_filtered_by_a_under(ClearFilterField::OnSelection);
    shell.picker.highlight_rank(1);

    shell.logic(
        &eframe::egui::Context::default(),
        FrameEvents {
            focus_lost: true,
            ..Default::default()
        },
    );

    assert!(shell.is_hidden());
    assert_field_kept(&shell, ClearFilterField::OnSelection);
}

#[test]
fn a_focus_loss_in_settings_keeps_the_field_under_on_selection() {
    let mut shell = shell_filtered_by_a_under(ClearFilterField::OnSelection);
    shell.picker.highlight_rank(1);
    shell.open_settings();

    shell.logic(
        &eframe::egui::Context::default(),
        FrameEvents {
            focus_lost: true,
            ..Default::default()
        },
    );

    assert!(shell.is_hidden());
    assert!(shell.settings_open());
    assert_field_kept(&shell, ClearFilterField::OnSelection);
}

#[test]
fn a_keybind_while_shown_empties_the_field_under_always() {
    let mut shell = shell_filtered_by_a_under(ClearFilterField::Always);

    shell.logic(
        &eframe::egui::Context::default(),
        FrameEvents {
            keybind_pressed: true,
            ..Default::default()
        },
    );

    assert!(shell.is_hidden());
    assert_field_cleared(&shell);
}

#[test]
fn a_keybind_while_shown_keeps_the_field_under_on_selection() {
    let mut shell = shell_filtered_by_a_under(ClearFilterField::OnSelection);
    shell.picker.highlight_rank(1);

    shell.logic(
        &eframe::egui::Context::default(),
        FrameEvents {
            keybind_pressed: true,
            ..Default::default()
        },
    );

    assert!(shell.is_hidden());
    assert_field_kept(&shell, ClearFilterField::OnSelection);
}

#[test]
fn a_close_action_empties_the_field_under_always() {
    let mut shell = shell_filtered_by_a_under(ClearFilterField::Always);

    shell.apply_action(&eframe::egui::Context::default(), AppAction::Close);

    assert!(shell.is_hidden());
    assert_field_cleared(&shell);
}

#[test]
fn a_close_action_keeps_the_field_under_on_selection() {
    let mut shell = shell_filtered_by_a_under(ClearFilterField::OnSelection);
    shell.picker.highlight_rank(1);

    shell.apply_action(&eframe::egui::Context::default(), AppAction::Close);

    assert!(shell.is_hidden());
    assert_field_kept(&shell, ClearFilterField::OnSelection);
}

#[test]
fn enter_clears_the_field_under_both_choices() {
    for choice in [ClearFilterField::Always, ClearFilterField::OnSelection] {
        let mut shell = shell_filtered_by_a_under(choice);
        shell.picker.highlight_rank(1);

        press_enter(&mut shell);

        assert_selection_cleared_the_query(&mut shell, "beta");
    }
}

#[test]
fn a_double_click_selection_clears_the_field_under_both_choices() {
    for choice in [ClearFilterField::Always, ClearFilterField::OnSelection] {
        let mut shell = shell_filtered_by_a_under(choice);
        let ctx = eframe::egui::Context::default();

        shell.handle_pane_event(&ctx, PaneEvent::EntryDoubleClicked(1));

        assert_selection_cleared_the_query(&mut shell, "beta");
    }
}

#[test]
fn enter_with_no_highlight_keeps_the_field_under_both_choices() {
    for choice in [ClearFilterField::Always, ClearFilterField::OnSelection] {
        let mut shell = shell_filtered_by_a_under(choice);
        shell.query = "zzz".to_owned();

        press_enter(&mut shell);

        assert!(shell.take_pending_write().is_none());
        assert_eq!(shell.query, "zzz", "{choice:?}");
        assert!(result_texts(&shell).is_empty(), "{choice:?}");
        assert_eq!(shell.picker.highlight(), None, "{choice:?}");
        assert!(!shell.is_hidden());
    }
}

#[test]
fn done_in_settings_keeps_the_field_under_both_choices() {
    for choice in [ClearFilterField::Always, ClearFilterField::OnSelection] {
        let mut shell = shell_filtered_by_a_under(choice);
        shell.picker.highlight_rank(1);
        shell.open_settings();

        shell.handle_settings_event(
            &eframe::egui::Context::default(),
            SettingsEvent::Done,
            PANES_WIDTH,
        );

        assert!(!shell.settings_open());
        assert!(!shell.is_hidden());
        assert_field_kept(&shell, choice);
    }
}

#[test]
fn escape_in_settings_keeps_the_field_under_both_choices() {
    for choice in [ClearFilterField::Always, ClearFilterField::OnSelection] {
        let mut shell = shell_filtered_by_a_under(choice);
        shell.picker.highlight_rank(1);
        shell.open_settings();

        press_key(&mut shell, eframe::egui::Key::Escape);

        assert!(!shell.settings_open());
        assert!(!shell.is_hidden());
        assert_field_kept(&shell, choice);
    }
}

#[test]
fn a_keybind_in_settings_keeps_the_field_under_both_choices() {
    for choice in [ClearFilterField::Always, ClearFilterField::OnSelection] {
        let mut shell = shell_filtered_by_a_under(choice);
        shell.picker.highlight_rank(1);
        shell.open_settings();

        shell.logic(
            &eframe::egui::Context::default(),
            FrameEvents {
                keybind_pressed: true,
                ..Default::default()
            },
        );

        assert!(!shell.settings_open());
        assert!(!shell.is_hidden());
        assert_field_kept(&shell, choice);
    }
}

#[test]
fn escape_on_the_gear_keeps_the_field_under_both_choices() {
    for choice in [ClearFilterField::Always, ClearFilterField::OnSelection] {
        let mut shell = shell_filtered_by_a_under(choice);
        shell.picker.highlight_rank(1);
        shell.keyboard.handle(
            rappel_core::Key::Tab,
            rappel_core::Modifiers::default(),
            rappel_core::KeyContext {
                has_highlight: true,
            },
        );
        assert_eq!(shell.keyboard.focus(), Focus::Gear);

        press_key(&mut shell, eframe::egui::Key::Escape);

        assert_eq!(shell.keyboard.focus(), Focus::Filter);
        assert!(!shell.is_hidden());
        assert_field_kept(&shell, choice);
    }
}

#[test]
fn typing_a_on_the_gear_moves_focus_to_filter_and_types_into_the_query() {
    let mut shell = shell_with_two_entries();
    let ctx = super::harness::frame_context();
    super::harness::render_frame_with_logic(&mut shell, &ctx, Vec::new());
    ctx.memory_mut(|memory| memory.surrender_focus(shell.filter_id));
    assert!(!ctx.memory(|memory| memory.has_focus(shell.filter_id)));
    focus_gear(&mut shell);

    super::harness::render_frame_with_logic(
        &mut shell,
        &ctx,
        vec![
            Event::Key {
                key: eframe::egui::Key::A,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: Modifiers::NONE,
            },
            Event::Text("a".to_owned()),
        ],
    );

    assert_eq!(shell.keyboard.focus(), Focus::Filter);
    assert_eq!(shell.query, "a");
    assert!(ctx.memory(|memory| memory.has_focus(shell.filter_id)));
}

#[test]
fn a_character_on_the_gear_lands_at_the_filters_existing_caret() {
    let mut shell = shell_filtered_by_a();
    let ctx = super::harness::frame_context();
    super::harness::render_frame_with_logic(&mut shell, &ctx, Vec::new());
    let mut state = eframe::egui::text_edit::TextEditState::load(&ctx, shell.filter_id)
        .expect("the filter field has text edit state after a frame");
    state
        .cursor
        .set_char_range(Some(eframe::egui::text::CCursorRange::one(
            eframe::egui::text::CCursor::new(0),
        )));
    state.store(&ctx, shell.filter_id);
    focus_gear(&mut shell);

    super::harness::render_frame_with_logic(
        &mut shell,
        &ctx,
        vec![
            Event::Key {
                key: eframe::egui::Key::B,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: Modifiers::NONE,
            },
            Event::Text("b".to_owned()),
        ],
    );

    assert_eq!(shell.keyboard.focus(), Focus::Filter);
    assert_eq!(shell.query, "ba");
}

#[test]
fn space_on_the_gear_opens_settings_and_leaves_the_query_unchanged() {
    let mut shell = shell_filtered_by_a();
    let ctx = super::harness::frame_context();
    super::harness::render_frame_with_logic(&mut shell, &ctx, Vec::new());
    focus_gear(&mut shell);

    super::harness::render_frame_with_logic(
        &mut shell,
        &ctx,
        vec![
            Event::Key {
                key: eframe::egui::Key::Space,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: Modifiers::NONE,
            },
            Event::Text(" ".to_owned()),
        ],
    );

    assert!(shell.settings_open());
    assert_eq!(shell.query, "a");
    assert!(!shell.is_hidden());
    assert_eq!(shell.keyboard.focus(), Focus::Gear);
}

#[test]
fn enter_on_the_gear_opens_settings_and_keeps_focus_on_the_gear() {
    let mut shell = shell_with_two_entries();
    let ctx = super::harness::frame_context();
    super::harness::render_frame_with_logic(&mut shell, &ctx, Vec::new());
    focus_gear(&mut shell);

    super::harness::render_frame_with_logic(
        &mut shell,
        &ctx,
        vec![Event::Key {
            key: eframe::egui::Key::Enter,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Modifiers::NONE,
        }],
    );

    assert!(shell.settings_open());
    assert_eq!(shell.keyboard.focus(), Focus::Gear);
}

#[test]
fn pasting_on_the_gear_moves_focus_to_filter_and_applies_the_paste() {
    let mut shell = shell_with_two_entries();
    let ctx = super::harness::frame_context();
    super::harness::render_frame_with_logic(&mut shell, &ctx, Vec::new());
    focus_gear(&mut shell);

    super::harness::render_frame_with_logic(
        &mut shell,
        &ctx,
        vec![Event::Paste("pasted".to_owned())],
    );

    assert_eq!(shell.keyboard.focus(), Focus::Filter);
    assert_eq!(shell.query, "pasted");
    assert!(ctx.memory(|memory| memory.has_focus(shell.filter_id)));
}

#[test]
fn ctrl_f_keeps_the_field_under_both_choices() {
    for choice in [ClearFilterField::Always, ClearFilterField::OnSelection] {
        let mut shell = shell_filtered_by_a_under(choice);

        shell.apply_action(
            &eframe::egui::Context::default(),
            AppAction::ToggleFilterMode,
        );

        assert_eq!(shell.query, "a", "{choice:?}");
        assert_eq!(result_texts(&shell), ["beta", "alpha"], "{choice:?}");
        assert_eq!(shell.picker.highlight(), Some(0), "{choice:?}");
    }
}

#[test]
fn a_tray_click_on_a_visible_window_keeps_the_field_under_both_choices() {
    for choice in [ClearFilterField::Always, ClearFilterField::OnSelection] {
        let mut shell = shell_filtered_by_a_under(choice);

        shell.logic(
            &eframe::egui::Context::default(),
            FrameEvents {
                tray_clicked: true,
                ..Default::default()
            },
        );

        assert!(!shell.is_hidden());
        assert_eq!(shell.query, "a", "{choice:?}");
        assert_eq!(result_texts(&shell), ["alpha", "beta"], "{choice:?}");
        assert_eq!(shell.picker.highlight(), Some(0), "{choice:?}");
        assert_eq!(
            shell.picker.highlighted().unwrap().display_text(),
            "alpha",
            "{choice:?}"
        );
    }
}

#[test]
fn the_first_frame_keeps_the_field_under_both_choices() {
    for choice in [ClearFilterField::Always, ClearFilterField::OnSelection] {
        let mut shell = shell_filtered_by_a_under(choice);
        restart_first_frame(&mut shell);

        shell.logic(&eframe::egui::Context::default(), FrameEvents::default());

        assert!(!shell.is_hidden());
        assert_eq!(shell.query, "a", "{choice:?}");
        assert_eq!(result_texts(&shell), ["alpha", "beta"], "{choice:?}");
        assert_eq!(shell.picker.highlight(), Some(0), "{choice:?}");
        assert_eq!(
            shell.picker.highlighted().unwrap().display_text(),
            "alpha",
            "{choice:?}"
        );
    }
}

#[test]
fn reopening_after_a_hide_under_always_shows_an_empty_field_and_the_whole_history() {
    let mut shell = shell_filtered_by_a_under(ClearFilterField::Always);
    let ctx = eframe::egui::Context::default();
    press_key(&mut shell, eframe::egui::Key::Escape);
    assert!(shell.is_hidden());

    shell.logic(
        &ctx,
        FrameEvents {
            keybind_pressed: true,
            ..Default::default()
        },
    );

    assert!(!shell.is_hidden());
    assert_field_cleared(&shell);
}

#[test]
fn reopening_after_a_hide_under_on_selection_shows_the_kept_field() {
    let mut shell = shell_filtered_by_a_under(ClearFilterField::OnSelection);
    press_key(&mut shell, eframe::egui::Key::Escape);

    shell.logic(
        &eframe::egui::Context::default(),
        FrameEvents {
            keybind_pressed: true,
            ..Default::default()
        },
    );

    assert!(!shell.is_hidden());
    assert_eq!(shell.query, "a");
    assert_eq!(result_texts(&shell), ["alpha", "beta"]);
    assert_eq!(shell.picker.highlight(), Some(0));
    assert_eq!(shell.picker.highlighted().unwrap().display_text(), "alpha");
}

#[test]
fn restore_defaults_puts_the_always_choice_into_effect_at_once() {
    let mut shell = shell_filtered_by_a_under(ClearFilterField::OnSelection);
    let ctx = eframe::egui::Context::default();
    shell.open_settings();

    shell.restore_defaults(&ctx);
    assert_eq!(
        shell.settings().clear_filter_field,
        ClearFilterField::Always
    );

    shell.logic(
        &ctx,
        FrameEvents {
            focus_lost: true,
            ..Default::default()
        },
    );

    assert!(shell.is_hidden());
    assert_field_cleared(&shell);
}

#[test]
fn switching_to_on_selection_in_settings_keeps_the_field_and_highlight_on_focus_loss() {
    let mut shell = shell_filtered_by_a_under(ClearFilterField::Always);
    let ctx = eframe::egui::Context::default();
    shell.picker.highlight_rank(1);
    shell.open_settings();
    shell.handle_settings_event(
        &ctx,
        SettingsEvent::ClearFilterField(ClearFilterField::OnSelection),
        PANES_WIDTH,
    );

    shell.logic(
        &ctx,
        FrameEvents {
            focus_lost: true,
            ..Default::default()
        },
    );

    assert!(shell.is_hidden());
    assert_field_kept(&shell, ClearFilterField::OnSelection);
}

#[test]
fn saving_the_clear_choice_leaves_a_pending_filter_mode_for_settings_close() {
    let mut shell = shell_filtered_by_a();
    let ctx = eframe::egui::Context::default();
    shell.open_settings();
    shell.handle_settings_event(
        &ctx,
        SettingsEvent::FilterMode(FilterMode::Substring),
        PANES_WIDTH,
    );

    shell.handle_settings_event(
        &ctx,
        SettingsEvent::ClearFilterField(ClearFilterField::Always),
        PANES_WIDTH,
    );

    assert_eq!(shell.picker.mode(), FilterMode::Fuzzy);
    assert_eq!(result_texts(&shell), ["alpha", "beta"]);

    shell.close_settings();

    assert_eq!(shell.picker.mode(), FilterMode::Substring);
}

#[test]
fn captures_in_a_summon_frame_are_applied_before_the_summon() {
    let mut shell = shell_with_two_entries();
    let ctx = eframe::egui::Context::default();
    shell.apply_action(&ctx, AppAction::Close);
    assert!(shell.is_hidden());

    shell.logic(
        &ctx,
        FrameEvents {
            captures: vec![CapturedContent::text("new")],
            keybind_pressed: true,
            ..Default::default()
        },
    );

    assert!(!shell.is_hidden());
    assert_eq!(shell.picker.highlight(), Some(0));
    assert_eq!(shell.picker.highlighted().unwrap().display_text(), "new");
}

#[test]
fn a_queued_capture_hands_over_its_content_rather_than_its_text() {
    let mut shell = settled_shell();
    let ctx = eframe::egui::Context::default();
    let mut fingerprint = ContentFingerprint::builder();
    fingerprint.block(49161, b"png bytes");
    let content = CapturedContent::new(
        "Image: 4×3, PNG",
        Kind::Image,
        Bundle::new(vec![Representation::with_role(
            49161,
            "PNG",
            Some(70),
            Some(Arc::from(&b"png bytes"[..])),
            FormatRole::Content,
        )]),
        None,
        fingerprint.finish(),
    );

    shell.logic(
        &ctx,
        FrameEvents {
            captures: vec![content.clone()],
            ..Default::default()
        },
    );

    let entry = shell
        .picker
        .results()
        .next()
        .expect("the queued capture")
        .entry()
        .clone();
    assert_eq!(shell.picker.results().count(), 1, "one capture, one entry");
    assert_eq!(entry.display_text(), "Image: 4×3, PNG");
    assert_eq!(entry.kind(), Kind::Image);
    assert_eq!(entry.bundle().len(), 1);
    let representation = entry.bundle().get(0).expect("the recorded representation");
    assert_eq!(representation.label(), "PNG");
    assert_eq!(
        representation.bytes().map(|bytes| &bytes[..]),
        Some(&b"png bytes"[..])
    );
    assert_eq!(entry.fingerprint(), content.fingerprint());

    shell.picker.highlight_rank(0);
    press_enter(&mut shell);
    let staged = shell
        .take_pending_write()
        .expect("selection stages the captured content");
    assert_eq!(staged.kind(), Kind::Image);
    assert_eq!(staged.bundle().len(), 1);
}

/// A shell taken to hidden through a Close on a separate context, so the
/// commands queued by the summon under test stand alone.
fn hidden_shell() -> UiShell {
    let mut shell = settled_shell();
    shell.apply_action(&eframe::egui::Context::default(), AppAction::Close);
    assert!(shell.is_hidden());
    shell
}

fn viewport_commands(ctx: &eframe::egui::Context) -> Vec<ViewportCommand> {
    ctx.viewport(|viewport| viewport.commands.clone())
}

/// Seeds the headless context's viewport info for the frame under test.
fn seed_viewport(ctx: &eframe::egui::Context, outer_rect: Option<Rect>, pixels_per_point: f32) {
    ctx.input_mut(|input| {
        let info = input
            .raw
            .viewports
            .get_mut(&eframe::egui::ViewportId::ROOT)
            .expect("the headless root viewport");
        info.outer_rect = outer_rect;
        info.native_pixels_per_point = Some(pixels_per_point);
        input.pixels_per_point = pixels_per_point;
    });
}

/// The viewport geometry a headless frame reports in egui points, plus the
/// monitor's native scale.
#[derive(Clone, Copy)]
struct ViewportGeometry {
    outer_rect: Option<Rect>,
    inner_rect: Option<Rect>,
    native_pixels_per_point: f32,
}

impl ViewportGeometry {
    /// A native 1.0-scale monitor window of the given native logical size,
    /// displayed at `interface_scale`; its viewport rects are in egui points.
    fn native_logical(width: f32, height: f32, interface_scale: f32) -> Self {
        let rect = Rect::from_min_size(
            pos2(0.0, 0.0),
            vec2(width / interface_scale, height / interface_scale),
        );
        Self {
            outer_rect: Some(rect),
            inner_rect: Some(rect),
            native_pixels_per_point: 1.0,
        }
    }
}

fn apply_viewport_geometry(info: &mut eframe::egui::ViewportInfo, geometry: ViewportGeometry) {
    info.outer_rect = geometry.outer_rect;
    info.inner_rect = geometry.inner_rect;
    info.native_pixels_per_point = Some(geometry.native_pixels_per_point);
}

/// Seeds a headless context with an active Interface Scale and realistic
/// viewport geometry for a direct logic pass.
fn seed_viewport_at_interface_scale(
    ctx: &eframe::egui::Context,
    geometry: ViewportGeometry,
    interface_scale: f32,
) {
    ctx.options_mut(|options| options.zoom_factor = interface_scale);
    ctx.input_mut(|input| {
        let info = input
            .raw
            .viewports
            .get_mut(&ViewportId::ROOT)
            .expect("the headless root viewport");
        apply_viewport_geometry(info, geometry);
        input.pixels_per_point = interface_scale * geometry.native_pixels_per_point;
    });
}

/// A shell backed by a saved settings file, with its store and tempdir kept
/// alive for the test.
fn saved_shell(settings: Settings) -> (tempfile::TempDir, SettingsStore, UiShell) {
    let dir = tempfile::tempdir().unwrap();
    let store = SettingsStore::at(dir.path().join("settings.toml"));
    store.save(&settings).unwrap();
    let shell = UiShell::new(SettingsKeeper::load(Some(store.clone())));
    (dir, store, shell)
}

/// Stands in for a saved settings file so any rewrite, including one that
/// would produce identical bytes, is visible.
const UNTOUCHED_SETTINGS_FILE: &str = "# untouched\n";

fn mark_settings_file_untouched(store: &SettingsStore) {
    std::fs::write(store.path(), UNTOUCHED_SETTINGS_FILE).unwrap();
}

fn assert_settings_file_untouched(store: &SettingsStore) {
    assert_eq!(
        std::fs::read_to_string(store.path()).unwrap(),
        UNTOUCHED_SETTINGS_FILE
    );
}

fn assert_settings_persisted(store: &SettingsStore, expected: &Settings) {
    let text = std::fs::read_to_string(store.path()).unwrap();
    assert_ne!(
        text, UNTOUCHED_SETTINGS_FILE,
        "the settings file was not rewritten"
    );
    assert_eq!(&SettingsStore::parse(&text), expected);
}

/// A shell whose store path has a regular file as its parent, so every save
/// fails until the returned blocker is removed.
fn failing_store_shell(
    settings: Settings,
) -> (
    tempfile::TempDir,
    std::path::PathBuf,
    SettingsStore,
    UiShell,
) {
    let dir = tempfile::tempdir().unwrap();
    let blocker = dir.path().join("blocked");
    std::fs::write(&blocker, "block").unwrap();
    let store = SettingsStore::at(blocker.join("settings.toml"));
    let mut shell = UiShell::new(SettingsKeeper::new(settings, Some(store.clone())));
    settle_launch(&mut shell);
    (dir, blocker, store, shell)
}

/// Runs one logic-and-ui frame with realistic viewport geometry and reports
/// the viewport commands it queued.
fn run_shell_frame(
    shell: &mut UiShell,
    ctx: &eframe::egui::Context,
    geometry: ViewportGeometry,
    events: FrameEvents,
) -> Vec<ViewportCommand> {
    let mut raw = RawInput {
        screen_rect: geometry.inner_rect,
        ..Default::default()
    };
    if let Some(info) = raw.viewports.get_mut(&ViewportId::ROOT) {
        apply_viewport_geometry(info, geometry);
    }
    let mut events = Some(events);
    let output = ctx.run_ui(raw, |ui| {
        shell.logic(ui.ctx(), events.take().unwrap_or_default());
        shell.ui(ui);
    });
    let commands = output
        .viewport_output
        .get(&ViewportId::ROOT)
        .map(|viewport| viewport.commands.clone())
        .unwrap_or_default();
    output.drop_without_applying_deltas();
    commands
}

fn inner_size_commands(commands: &[ViewportCommand]) -> Vec<Vec2> {
    commands
        .iter()
        .filter_map(|command| match command {
            ViewportCommand::InnerSize(size) => Some(*size),
            _ => None,
        })
        .collect()
}

fn assert_vec2_close(actual: Vec2, expected: Vec2) {
    assert!(
        (actual.x - expected.x).abs() < 1e-3 && (actual.y - expected.y).abs() < 1e-3,
        "expected {expected:?}, got {actual:?}"
    );
}

fn assert_pos2_close(actual: eframe::egui::Pos2, expected: eframe::egui::Pos2) {
    assert!(
        (actual.x - expected.x).abs() < 1e-3 && (actual.y - expected.y).abs() < 1e-3,
        "expected {expected:?}, got {actual:?}"
    );
}

fn cursor_monitor(work_area: WorkArea, scale_factor: f64) -> CursorMonitor {
    CursorMonitor {
        work_area,
        scale_factor,
    }
}

fn summon_events(cursor_monitor: Option<CursorMonitor>) -> FrameEvents {
    FrameEvents {
        keybind_pressed: true,
        cursor_monitor,
        ..Default::default()
    }
}

#[test]
fn a_keybind_summon_moves_the_hidden_window_before_showing_it() {
    let mut shell = hidden_shell();
    let ctx = eframe::egui::Context::default();
    seed_viewport(&ctx, Some(window_rect()), 1.0);

    shell.logic(
        &ctx,
        summon_events(Some(cursor_monitor(PRIMARY_WORK_AREA, 1.0))),
    );

    assert_eq!(
        viewport_commands(&ctx),
        vec![
            ViewportCommand::OuterPosition(pos2(560.0, 216.0)),
            ViewportCommand::Visible(true),
        ]
    );
}

#[test]
fn a_summon_without_a_cursor_monitor_only_shows() {
    let mut shell = hidden_shell();
    let ctx = eframe::egui::Context::default();
    seed_viewport(&ctx, Some(window_rect()), 1.0);

    shell.logic(&ctx, summon_events(None));

    assert_eq!(
        viewport_commands(&ctx),
        vec![ViewportCommand::Visible(true)]
    );
}

#[test]
fn a_summon_without_an_outer_rect_only_shows() {
    let mut shell = hidden_shell();
    let ctx = eframe::egui::Context::default();
    seed_viewport(&ctx, None, 1.0);

    shell.logic(
        &ctx,
        summon_events(Some(cursor_monitor(PRIMARY_WORK_AREA, 1.0))),
    );

    assert_eq!(
        viewport_commands(&ctx),
        vec![ViewportCommand::Visible(true)]
    );
}

#[test]
fn a_summon_divides_the_physical_placement_by_the_window_scale() {
    let mut shell = hidden_shell();
    let ctx = eframe::egui::Context::default();
    seed_viewport(&ctx, Some(window_rect()), 1.5);

    shell.logic(
        &ctx,
        summon_events(Some(cursor_monitor(PRIMARY_WORK_AREA, 1.0))),
    );

    assert_eq!(
        viewport_commands(&ctx),
        vec![
            ViewportCommand::OuterPosition(pos2((560.0 / 1.5) as f32, 144.0)),
            ViewportCommand::Visible(true),
        ]
    );
}

#[test]
fn a_summon_sizes_the_window_in_the_target_monitors_physical_pixels() {
    let mut shell = hidden_shell();
    let ctx = eframe::egui::Context::default();
    seed_viewport(&ctx, Some(window_rect()), 1.0);

    shell.logic(
        &ctx,
        summon_events(Some(cursor_monitor(
            WorkArea {
                left: 1920.0,
                top: 0.0,
                right: 3840.0,
                bottom: 1008.0,
            },
            1.5,
        ))),
    );

    assert_eq!(
        viewport_commands(&ctx),
        vec![
            ViewportCommand::OuterPosition(pos2(2280.0, 54.0)),
            ViewportCommand::Visible(true),
        ]
    );
}

#[test]
fn a_summon_at_150_percent_interface_scale_places_native_logical_size_in_viewport_points() {
    let mut shell = hidden_shell();
    let ctx = eframe::egui::Context::default();
    seed_viewport_at_interface_scale(
        &ctx,
        ViewportGeometry::native_logical(800.0, 600.0, 1.5),
        1.5,
    );

    shell.logic(
        &ctx,
        summon_events(Some(cursor_monitor(PRIMARY_WORK_AREA, 1.0))),
    );

    let commands = viewport_commands(&ctx);
    assert_eq!(commands.len(), 2);
    match commands[0] {
        ViewportCommand::OuterPosition(position) => {
            assert_pos2_close(position, pos2(373.333_34, 144.0));
        }
        ref other => panic!("expected an OuterPosition command, got {other:?}"),
    }
    assert_eq!(&commands[1..], &[ViewportCommand::Visible(true)]);
}

#[test]
fn a_keybind_summon_records_the_queued_placement_target() {
    let mut shell = hidden_shell();
    let ctx = eframe::egui::Context::default();
    seed_viewport(&ctx, Some(window_rect()), 1.0);

    shell.logic(
        &ctx,
        summon_events(Some(cursor_monitor(PRIMARY_WORK_AREA, 1.0))),
    );

    let position = match viewport_commands(&ctx).first() {
        Some(ViewportCommand::OuterPosition(position)) => *position,
        other => panic!("expected an OuterPosition command first, got {other:?}"),
    };
    assert_eq!(position, pos2(560.0, 216.0));
    assert_eq!(shell.picker_placement_target(), Some(position));
}

#[test]
fn a_keybind_summon_records_the_scaled_placement_target() {
    let mut shell = hidden_shell();
    let ctx = eframe::egui::Context::default();
    seed_viewport(&ctx, Some(window_rect()), 1.5);

    shell.logic(
        &ctx,
        summon_events(Some(cursor_monitor(PRIMARY_WORK_AREA, 1.0))),
    );

    let position = match viewport_commands(&ctx).first() {
        Some(ViewportCommand::OuterPosition(position)) => *position,
        other => panic!("expected an OuterPosition command first, got {other:?}"),
    };
    assert_pos2_close(position, pos2((560.0 / 1.5) as f32, 144.0));
    assert_eq!(shell.picker_placement_target(), Some(position));
}

#[test]
fn a_summon_without_a_cursor_monitor_records_no_placement_target() {
    let mut shell = hidden_shell();
    let ctx = eframe::egui::Context::default();
    seed_viewport(&ctx, Some(window_rect()), 1.0);

    shell.logic(&ctx, summon_events(None));

    assert_eq!(shell.picker_placement_target(), None);
}

#[test]
fn a_summon_without_an_outer_rect_records_no_placement_target() {
    let mut shell = hidden_shell();
    let ctx = eframe::egui::Context::default();
    seed_viewport(&ctx, None, 1.0);

    shell.logic(
        &ctx,
        summon_events(Some(cursor_monitor(PRIMARY_WORK_AREA, 1.0))),
    );

    assert_eq!(shell.picker_placement_target(), None);
}

#[test]
fn hiding_clears_the_picker_placement_target() {
    for by_escape in [true, false] {
        let mut shell = hidden_shell();
        let ctx = eframe::egui::Context::default();
        seed_viewport(&ctx, Some(window_rect()), 1.0);
        shell.logic(
            &ctx,
            summon_events(Some(cursor_monitor(PRIMARY_WORK_AREA, 1.0))),
        );
        assert!(
            shell.picker_placement_target().is_some(),
            "{by_escape}: the summon records a target"
        );

        if by_escape {
            press_key(&mut shell, eframe::egui::Key::Escape);
        } else {
            shell.logic(
                &eframe::egui::Context::default(),
                FrameEvents {
                    focus_lost: true,
                    ..Default::default()
                },
            );
        }

        assert!(shell.is_hidden(), "{by_escape}");
        assert_eq!(shell.picker_placement_target(), None, "{by_escape}");
    }
}

#[test]
fn a_summon_without_a_cursor_monitor_clears_a_previous_placement_target() {
    let mut shell = hidden_shell();
    let ctx = eframe::egui::Context::default();
    seed_viewport(&ctx, Some(window_rect()), 1.0);
    shell.logic(
        &ctx,
        summon_events(Some(cursor_monitor(PRIMARY_WORK_AREA, 1.0))),
    );
    assert!(shell.picker_placement_target().is_some());

    let second = eframe::egui::Context::default();
    seed_viewport(&second, Some(window_rect()), 1.0);
    shell.logic(
        &second,
        FrameEvents {
            tray_clicked: true,
            ..Default::default()
        },
    );

    assert_eq!(shell.picker_placement_target(), None);
}

/// A fresh shell whose first frame has not run yet, so the one-shot
/// summon still fires on its next `logic` pass.
fn unlaunched_shell() -> UiShell {
    UiShell::new(SettingsKeeper::load(None))
}

#[test]
fn the_first_frame_places_the_window_before_showing_and_focusing_it() {
    let mut shell = unlaunched_shell();
    let ctx = eframe::egui::Context::default();
    seed_viewport(&ctx, Some(window_rect()), 1.0);

    shell.logic(
        &ctx,
        FrameEvents {
            cursor_monitor: Some(cursor_monitor(PRIMARY_WORK_AREA, 1.0)),
            ..Default::default()
        },
    );

    let mut expected = vec![
        ViewportCommand::OuterPosition(pos2(560.0, 216.0)),
        ViewportCommand::Visible(true),
    ];
    expected.extend(first_frame_focus());
    assert_eq!(viewport_commands(&ctx), expected);
    assert!(!shell.is_hidden());
}

#[test]
fn the_first_frame_without_a_cursor_monitor_only_shows_and_focuses() {
    let mut shell = unlaunched_shell();
    let ctx = eframe::egui::Context::default();
    seed_viewport(&ctx, Some(window_rect()), 1.0);

    shell.logic(&ctx, FrameEvents::default());

    let mut expected = vec![ViewportCommand::Visible(true)];
    expected.extend(first_frame_focus());
    assert_eq!(viewport_commands(&ctx), expected);
    assert!(!shell.is_hidden());
}

#[test]
fn the_first_frame_with_no_outer_rect_only_shows_and_focuses() {
    let mut shell = unlaunched_shell();
    let ctx = eframe::egui::Context::default();
    seed_viewport(&ctx, None, 1.0);

    shell.logic(
        &ctx,
        FrameEvents {
            cursor_monitor: Some(cursor_monitor(PRIMARY_WORK_AREA, 1.0)),
            ..Default::default()
        },
    );

    let mut expected = vec![ViewportCommand::Visible(true)];
    expected.extend(first_frame_focus());
    assert_eq!(viewport_commands(&ctx), expected);
    assert!(!shell.is_hidden());
}

#[test]
fn only_the_first_frame_carries_the_position_command() {
    let mut shell = unlaunched_shell();
    let ctx = eframe::egui::Context::default();
    seed_viewport(&ctx, Some(window_rect()), 1.0);
    let events = || FrameEvents {
        cursor_monitor: Some(cursor_monitor(PRIMARY_WORK_AREA, 1.0)),
        ..Default::default()
    };

    shell.logic(&ctx, events());
    assert!(
        viewport_commands(&ctx)
            .iter()
            .any(|command| matches!(command, ViewportCommand::OuterPosition(_)))
    );

    // A fresh context keeps the second frame's commands separate from the
    // first frame's, so only the frame under test is inspected.
    let second = eframe::egui::Context::default();
    seed_viewport(&second, Some(window_rect()), 1.0);
    shell.logic(&second, events());

    assert!(
        viewport_commands(&second)
            .iter()
            .all(|command| !matches!(command, ViewportCommand::OuterPosition(_)))
    );
}

#[test]
fn a_keybind_in_the_first_frame_reads_as_escape_while_shown() {
    let mut shell = unlaunched_shell();
    let ctx = eframe::egui::Context::default();
    seed_viewport(&ctx, Some(window_rect()), 1.0);

    shell.logic(
        &ctx,
        FrameEvents {
            keybind_pressed: true,
            cursor_monitor: Some(cursor_monitor(PRIMARY_WORK_AREA, 1.0)),
            ..Default::default()
        },
    );

    // The one-shot places the window first; the keybind is then judged
    // against the unchanged shown state and hides, as it does today.
    assert!(shell.is_hidden());
    let mut expected = vec![
        ViewportCommand::OuterPosition(pos2(560.0, 216.0)),
        ViewportCommand::Visible(true),
    ];
    expected.extend(first_frame_focus());
    expected.push(ViewportCommand::Visible(false));
    assert_eq!(viewport_commands(&ctx), expected);
}

#[test]
fn a_summon_step_leaves_a_summon_command_for_the_adapter() {
    let mut shell = hidden_shell();
    let ctx = eframe::egui::Context::default();

    shell.logic(&ctx, summon_events(None));

    assert_eq!(
        shell.take_pending_visibility(),
        Some(VisibilityCommand::Summon)
    );
}

#[test]
fn a_hide_step_leaves_a_hide_command_for_the_adapter() {
    let mut shell = settled_shell();
    let ctx = eframe::egui::Context::default();

    shell.logic(
        &ctx,
        FrameEvents {
            focus_lost: true,
            ..Default::default()
        },
    );

    assert_eq!(
        shell.take_pending_visibility(),
        Some(VisibilityCommand::Hide)
    );
}

#[test]
fn a_visibility_command_is_taken_once_then_stays_gone_until_a_new_step() {
    let mut shell = settled_shell();
    let ctx = eframe::egui::Context::default();

    shell.logic(
        &ctx,
        FrameEvents {
            focus_lost: true,
            ..Default::default()
        },
    );
    assert_eq!(
        shell.take_pending_visibility(),
        Some(VisibilityCommand::Hide)
    );
    assert_eq!(shell.take_pending_visibility(), None);

    // The hidden window summons on the next keybind, leaving a new
    // command that drains once as well.
    shell.logic(&ctx, summon_events(None));
    assert_eq!(
        shell.take_pending_visibility(),
        Some(VisibilityCommand::Summon)
    );
    assert_eq!(shell.take_pending_visibility(), None);
}

#[test]
fn a_workspace_change_and_a_keybind_summon_the_window_rather_than_hiding_it() {
    // The frame the user's repro judges: the window sits on an inactive
    // workspace with a pending workspace change, and the press means
    // "show it to me here" — a summon, never the hide-then-escape pair.
    let mut shell = settled_shell();
    let ctx = eframe::egui::Context::default();

    shell.logic(
        &ctx,
        FrameEvents {
            keybind_pressed: true,
            workspace_changed: true,
            ..Default::default()
        },
    );

    assert!(!shell.is_hidden());
    assert_eq!(
        shell.take_pending_visibility(),
        Some(VisibilityCommand::Summon)
    );
}

#[test]
fn a_workspace_change_consumed_by_a_summon_does_not_hide_on_the_next_frame() {
    // The pending change is discarded by the summon frame that consumes
    // it, so the frame after the summon — carrying no new input — leaves
    // the summoned window shown.
    let mut shell = hidden_shell();
    let ctx = eframe::egui::Context::default();

    shell.logic(
        &ctx,
        FrameEvents {
            keybind_pressed: true,
            workspace_changed: true,
            ..Default::default()
        },
    );

    assert!(!shell.is_hidden());
    assert_eq!(
        shell.take_pending_visibility(),
        Some(VisibilityCommand::Summon)
    );

    shell.logic(&ctx, FrameEvents::default());

    assert!(!shell.is_hidden());
    assert_eq!(shell.take_pending_visibility(), None);
}

#[test]
fn the_last_visibility_step_of_a_frame_wins() {
    let mut shell = settled_shell();
    let ctx = eframe::egui::Context::default();

    // A frame's events can never yield both steps (a focus loss needs the
    // window shown and unclicked, a summon needs it hidden or clicked), so
    // the net-effect contract is pinned at the step-execution seam: two
    // steps run in order, and the take returns the last command, never both.
    shell.carry_out_step(&ctx, Step::Summon, None);
    shell.carry_out_step(&ctx, Step::Hide, None);

    assert_eq!(
        shell.take_pending_visibility(),
        Some(VisibilityCommand::Hide)
    );
}

#[test]
fn no_executed_visibility_step_leaves_no_visibility_command() {
    let mut fresh = unlaunched_shell();
    assert_eq!(fresh.take_pending_visibility(), None);

    // The first frame's one-shot placement summon is not a step, so a
    // first frame with no events still leaves the seam empty.
    let mut first_frame = unlaunched_shell();
    first_frame.logic(&eframe::egui::Context::default(), FrameEvents::default());
    assert_eq!(first_frame.take_pending_visibility(), None);

    let mut shell = settled_shell();
    shell.logic(&eframe::egui::Context::default(), FrameEvents::default());

    assert_eq!(shell.take_pending_visibility(), None);
}

#[test]
fn a_keybind_while_shown_leaves_a_hide_command() {
    let mut shell = settled_shell();
    let ctx = eframe::egui::Context::default();

    shell.logic(
        &ctx,
        FrameEvents {
            keybind_pressed: true,
            ..Default::default()
        },
    );

    // The keybind resolves internally to a hide, so the seam only ever
    // carries the net intent.
    assert_eq!(
        shell.take_pending_visibility(),
        Some(VisibilityCommand::Hide)
    );
}

#[test]
fn page_size_is_one_row_until_a_frame_measures_a_row() {
    let shell = settled_shell();
    assert!(shell.row_measure.is_none());
    assert_eq!(shell.page_size(), 1);
}

#[test]
fn page_size_pages_by_the_rows_the_last_frame_measured() {
    let mut shell = settled_shell();
    shell.row_measure = Some(RowMeasure {
        viewport: 529.0,
        row_height: 35.0,
        gap: 3.0,
    });
    assert_eq!(shell.page_size(), 14);
}

/// The line heights the bundled font reports for the 13 px content face
/// and the 11 px metadata face. Guards the history list's row-height
/// derivation against bundled-font drift.
#[test]
fn the_bundled_font_reports_its_line_heights() {
    let ctx = eframe::egui::Context::default();
    install_fonts(&ctx);
    let mut measured = None;
    let output = ctx.run_ui(eframe::egui::RawInput::default(), |ui| {
        measured = Some(ui.painter().fonts_mut(|fonts| {
            (
                fonts.row_height(&eframe::egui::FontId::new(
                    13.0,
                    eframe::egui::FontFamily::Proportional,
                )),
                fonts.row_height(&eframe::egui::FontId::new(
                    11.0,
                    eframe::egui::FontFamily::Proportional,
                )),
            )
        }));
    });
    output.drop_without_applying_deltas();
    let (content, metadata) = measured.expect("the pass measures the fonts");
    assert!((content - 17.2).abs() < 0.1);
    assert!((metadata - 14.5).abs() < 0.1);
}

#[test]
fn a_pane_drag_applies_on_release_and_persists_on_hide() {
    let (_dir, store, mut shell) = saved_shell(Settings::default());
    settle_launch(&mut shell);
    let ctx = eframe::egui::Context::default();
    mark_settings_file_untouched(&store);

    shell.handle_gesture(
        &ctx,
        PaneGesture::DragStart(Grip::Edge),
        PANES_LEFT,
        PANES_WIDTH,
    );
    assert_eq!(shell.settings().left_pane_percent, 35);
    assert_settings_file_untouched(&store);

    shell.handle_gesture(
        &ctx,
        PaneGesture::Drag(Grip::Edge, 400.0),
        PANES_LEFT,
        PANES_WIDTH,
    );
    assert_eq!(shell.settings().left_pane_percent, 35);
    assert_settings_file_untouched(&store);

    shell.handle_gesture(
        &ctx,
        PaneGesture::DragEnd(Grip::Edge),
        PANES_LEFT,
        PANES_WIDTH,
    );
    assert_eq!(shell.settings().left_pane_percent, 50);
    assert_settings_file_untouched(&store);

    shell.apply_action(&ctx, AppAction::Close);
    assert!(shell.is_hidden());
    assert_settings_persisted(
        &store,
        &Settings {
            left_pane_percent: 50,
            ..Settings::default()
        },
    );
}

fn shell_with_settings(settings: Settings) -> UiShell {
    let mut shell = UiShell::new(SettingsKeeper::new(settings, None));
    settle_launch(&mut shell);
    shell
}

fn shell_with_two_entries() -> UiShell {
    let mut shell = settled_shell();
    shell.picker.capture(Capture::new(
        "alpha",
        RecencyTime::new(Duration::from_secs(1)),
    ));
    shell.picker.capture(Capture::new(
        "beta",
        RecencyTime::new(Duration::from_secs(2)),
    ));
    shell
}

/// Two entries matching the query "a", plus a newer one it filters out.
fn shell_filtered_by_a() -> UiShell {
    let mut shell = shell_with_two_entries();
    shell.picker.capture(Capture::new(
        "zed",
        RecencyTime::new(Duration::from_secs(3)),
    ));
    shell.query = "a".to_owned();
    shell.picker.set_query("a");
    shell
}

/// `shell_filtered_by_a` with the Clear Filter Field choice saved as
/// `choice` on the settings screen, which is then left.
fn shell_filtered_by_a_under(choice: ClearFilterField) -> UiShell {
    with_clear_filter_choice(shell_filtered_by_a(), choice)
}

/// Selects "beta", hides the window either by Escape or Close while that
/// Restore is pending, and asserts the hide and its resulting view.
fn manually_hide_a_pending_selection(
    choice: ClearFilterField,
    by_escape: bool,
) -> (UiShell, EntryId) {
    let mut shell = shell_filtered_by_a_under(choice);
    shell.picker.highlight_rank(1);
    let selected = shell.picker.highlighted().unwrap().id();
    press_enter(&mut shell);
    let write = shell
        .take_pending_write()
        .expect("selection stages a write");
    assert_staged_text(&write, "beta");

    let hide_ctx = eframe::egui::Context::default();
    if by_escape {
        press_key_in(&hide_ctx, eframe::egui::Key::Escape);
        shell.logic(&hide_ctx, FrameEvents::default());
    } else {
        shell.apply_action(&hide_ctx, AppAction::Close);
    }
    assert_hidden_once(&mut shell, &hide_ctx);
    match choice {
        ClearFilterField::Always => {
            assert_eq!(shell.query, "", "{choice:?} {by_escape}");
            assert_eq!(result_texts(&shell), ["zed", "beta", "alpha"]);
            assert_eq!(shell.picker.highlight(), Some(0));
            assert_eq!(shell.picker.highlighted().unwrap().display_text(), "zed");
        }
        ClearFilterField::OnSelection => {
            assert_eq!(shell.query, "a", "{choice:?} {by_escape}");
            assert_eq!(result_texts(&shell), ["alpha", "beta"]);
            assert_eq!(shell.picker.highlight(), Some(1));
            assert_eq!(shell.picker.highlighted().unwrap().id(), selected);
        }
    }
    (shell, selected)
}

/// `shell` with the Clear Filter Field choice saved as `choice` on the
/// settings screen, which is then left.
fn with_clear_filter_choice(mut shell: UiShell, choice: ClearFilterField) -> UiShell {
    shell.open_settings();
    shell.handle_settings_event(
        &eframe::egui::Context::default(),
        SettingsEvent::ClearFilterField(choice),
        PANES_WIDTH,
    );
    shell.close_settings();
    shell
}

/// A View-only entry's content: a non-text Kind whose one retained
/// Representation is a clipboard marker, so nothing can be written back.
fn view_only_content(text: &str) -> CapturedContent {
    let mut fingerprint = ContentFingerprint::builder();
    fingerprint.block(16, &[0, 0, 0, 0]);
    CapturedContent::new(
        text,
        Kind::Other,
        Bundle::new(vec![Representation::with_role(
            16,
            "CanIncludeInClipboardHistory",
            Some(4),
            Some(Arc::from(&[0u8, 0, 0, 0][..])),
            FormatRole::Marker,
        )]),
        None,
        fingerprint.finish(),
    )
}

/// Two entries with the restorable one newest: rank 0 selects, rank 1 is the
/// older View-only entry, reached by one step down.
fn shell_with_a_view_only_entry() -> UiShell {
    let mut shell = settled_shell();
    shell.picker.capture(Capture::from_content(
        view_only_content("scanned page"),
        RecencyTime::new(Duration::from_secs(1)),
    ));
    shell.picker.capture(Capture::new(
        "alpha",
        RecencyTime::new(Duration::from_secs(2)),
    ));
    shell.picker.highlight_rank(0);
    shell
}

/// `shell_with_a_view_only_entry` filtered by "a", which both entries match.
fn shell_filtered_by_a_with_a_view_only_entry() -> UiShell {
    shell_filtered_by_a_with_a_view_only_entry_under(ClearFilterField::OnSelection)
}

/// `shell_filtered_by_a_with_a_view_only_entry` with the Clear Filter Field
/// choice saved as `choice` on the settings screen, which is then left.
fn shell_filtered_by_a_with_a_view_only_entry_under(choice: ClearFilterField) -> UiShell {
    let mut shell = shell_with_a_view_only_entry();
    shell.query = "a".to_owned();
    shell.picker.set_query("a");
    with_clear_filter_choice(shell, choice)
}

/// Rank of the one View-only result.
fn view_only_rank(shell: &UiShell) -> usize {
    shell
        .picker
        .results()
        .position(|result| !result.entry().is_restorable())
        .expect("a View-only result")
}

/// Asserts the field still reads "a", with the two results it filters to
/// and "beta" highlighted.
fn assert_field_kept(shell: &UiShell, choice: ClearFilterField) {
    assert_eq!(shell.query, "a", "{choice:?} cleared the field");
    assert_eq!(result_texts(shell), ["alpha", "beta"], "{choice:?}");
    assert_eq!(shell.picker.highlight(), Some(1), "{choice:?}");
    assert_eq!(
        shell.picker.highlighted().unwrap().display_text(),
        "beta",
        "{choice:?}"
    );
}

/// Asserts the field is empty, with the whole History shown and its
/// newest entry highlighted.
fn assert_field_cleared(shell: &UiShell) {
    assert_eq!(shell.query, "");
    assert_eq!(result_texts(shell), ["zed", "beta", "alpha"]);
    assert_eq!(shell.picker.highlight(), Some(0));
    assert_eq!(shell.picker.highlighted().unwrap().display_text(), "zed");
}

/// The results' Entry texts in display order: the History, newest first,
/// under an empty query.
fn result_texts(shell: &UiShell) -> Vec<&str> {
    shell
        .picker
        .results()
        .map(|result| result.entry().display_text())
        .collect()
}

#[test]
fn closing_settings_restores_filter_focus_without_touching_query_or_highlight() {
    let mut shell = shell_filtered_by_a();
    shell.picker.highlight_rank(1);
    let selected = shell.picker.highlighted().unwrap().id();

    shell.open_settings();
    assert!(shell.settings_open());
    shell.close_settings();

    assert!(!shell.settings_open());
    assert_eq!(shell.query, "a");
    assert_eq!(result_texts(&shell), ["alpha", "beta"]);
    assert_eq!(shell.picker.highlight(), Some(1));
    assert_eq!(shell.picker.highlighted().unwrap().id(), selected);
    assert_eq!(shell.keyboard.focus(), Focus::Filter);
}

#[test]
fn gear_action_keybind_and_done_all_leave_settings() {
    let mut shell = shell_with_two_entries();
    let ctx = eframe::egui::Context::default();
    shell.apply_action(&ctx, AppAction::OpenSettings);
    assert!(shell.settings_open());

    shell.logic(
        &ctx,
        FrameEvents {
            focus_lost: true,
            ..Default::default()
        },
    );
    assert!(shell.is_hidden());
    shell.logic(
        &ctx,
        FrameEvents {
            keybind_pressed: true,
            ..Default::default()
        },
    );
    assert!(!shell.settings_open());
    assert!(!shell.is_hidden());

    shell.open_settings();
    shell.close_settings();
    assert!(!shell.settings_open());
}

#[test]
fn escape_cancels_capture_without_closing_settings() {
    let mut shell = shell_with_two_entries();
    shell.open_settings();
    shell.start_capture();
    assert!(shell.capturing_keybind);

    shell.cancel_capture();

    assert!(!shell.capturing_keybind);
    assert!(shell.settings_open());
}

#[test]
fn keybind_while_open_requests_a_hide_from_the_normal_view() {
    let mut shell = shell_with_two_entries();
    let ctx = eframe::egui::Context::default();
    assert!(!shell.is_hidden());

    shell.logic(
        &ctx,
        FrameEvents {
            keybind_pressed: true,
            ..Default::default()
        },
    );

    assert!(shell.is_hidden());
    assert!(!shell.settings_open());
}

#[test]
fn keybind_while_open_in_settings_leaves_settings_without_hiding() {
    let mut shell = shell_with_two_entries();
    shell.open_settings();

    shell.logic(
        &eframe::egui::Context::default(),
        FrameEvents {
            keybind_pressed: true,
            ..Default::default()
        },
    );

    assert!(!shell.settings_open());
    assert!(!shell.is_hidden());
}

#[test]
fn keybind_while_open_during_capture_cancels_only_the_capture() {
    let mut shell = shell_with_two_entries();
    shell.open_settings();
    shell.start_capture();

    shell.logic(
        &eframe::egui::Context::default(),
        FrameEvents {
            keybind_pressed: true,
            ..Default::default()
        },
    );

    assert!(!shell.capturing_keybind);
    assert!(shell.settings_open());
    assert!(!shell.is_hidden());
}

#[test]
fn keybind_while_open_hides_even_with_the_gear_focused() {
    let mut shell = shell_with_two_entries();
    shell.keyboard.handle(
        rappel_core::Key::Tab,
        rappel_core::Modifiers::default(),
        rappel_core::KeyContext {
            has_highlight: true,
        },
    );
    assert_eq!(shell.keyboard.focus(), Focus::Gear);

    shell.logic(
        &eframe::egui::Context::default(),
        FrameEvents {
            keybind_pressed: true,
            ..Default::default()
        },
    );

    assert!(shell.is_hidden());
}

#[test]
fn a_pane_press_while_the_gear_is_focused_returns_focus_to_the_filter() {
    let mut shell = shell_with_two_entries();
    shell.keyboard.handle(
        rappel_core::Key::Tab,
        rappel_core::Modifiers::default(),
        rappel_core::KeyContext {
            has_highlight: true,
        },
    );
    assert_eq!(shell.keyboard.focus(), Focus::Gear);

    shell.handle_pane_event(&eframe::egui::Context::default(), PaneEvent::PanePressed);

    assert_eq!(shell.keyboard.focus(), Focus::Filter);
}

#[test]
fn rebinding_saves_the_combo_and_queues_it_for_the_os_adapter() {
    let mut shell = shell_with_two_entries();
    let ctx = eframe::egui::Context::default();
    shell.open_settings();
    shell.finish_capture(&ctx, ctrl_k());
    assert!(shell.take_keybind_change().is_none());

    shell.start_capture();
    shell.finish_capture(&ctx, ctrl_k());

    assert_eq!(shell.settings().keybind, ctrl_k());
    assert!(!shell.capturing_keybind);
    assert_eq!(
        shell.take_keybind_change(),
        Some(KeybindChange {
            previous: Keybind::default(),
            current: ctrl_k(),
        })
    );
    assert!(shell.take_keybind_change().is_none());
}

#[test]
fn a_failed_registration_requires_a_rebind_without_deleting_the_saved_combo() {
    let mut shell = shell_with_two_entries();
    shell.report_keybind_registration(KeybindRegistration::Failed);

    assert!(shell.settings_open());
    assert_eq!(
        shell.keeper.keybind_registration(),
        KeybindRegistration::Failed
    );
    assert_eq!(shell.settings().keybind, Keybind::default());

    shell.report_keybind_registration(KeybindRegistration::Registered);
    assert_eq!(
        shell.keeper.keybind_registration(),
        KeybindRegistration::Registered
    );
}

#[test]
fn egui_builtin_keyboard_zoom_is_disabled() {
    let ctx = super::harness::frame_context();

    assert!(!ctx.options(|options| options.zoom_with_keyboard));
}

#[test]
fn a_saved_interface_scale_is_applied_before_the_first_rendered_frame() {
    let dir = tempfile::tempdir().unwrap();
    let store = SettingsStore::at(dir.path().join("settings.toml"));
    store
        .save(&Settings {
            interface_scale_percent: 150,
            ..Settings::default()
        })
        .unwrap();
    let mut shell = UiShell::new(SettingsKeeper::load(Some(store.clone())));
    let ctx = super::harness::frame_context();

    shell.logic(&ctx, FrameEvents::default());
    super::harness::render_frame(&mut shell, &ctx, Vec::new());

    assert_eq!(ctx.zoom_factor(), 1.5);
    assert_eq!(store.load().interface_scale_percent, 150);
}

#[test]
fn editing_interface_scale_applies_live_and_persists_on_hide() {
    let (_dir, store, mut shell) = saved_shell(Settings::default());
    settle_launch(&mut shell);
    let ctx = super::harness::frame_context();
    shell.open_settings();
    mark_settings_file_untouched(&store);

    shell
        .settings_form
        .set_draft(NumberField::InterfaceScalePercent, 150);
    shell.handle_settings_event(
        &ctx,
        SettingsEvent::Number(NumberField::InterfaceScalePercent),
        PANES_WIDTH,
    );

    assert_eq!(shell.settings().interface_scale_percent, 150);
    assert_settings_file_untouched(&store);
    super::harness::render_frame(&mut shell, &ctx, Vec::new());
    assert_eq!(ctx.zoom_factor(), 1.5);

    shell.apply_action(&ctx, AppAction::Close);
    assert!(shell.is_hidden());
    assert_settings_persisted(
        &store,
        &Settings {
            interface_scale_percent: 150,
            ..Settings::default()
        },
    );
}

#[test]
fn settings_zoom_shortcuts_apply_live_and_persist_on_hide() {
    let (_dir, store, mut shell) = saved_shell(Settings::default());
    settle_launch(&mut shell);
    let ctx = super::harness::frame_context();
    shell.logic(&ctx, FrameEvents::default());
    shell.open_settings();
    mark_settings_file_untouched(&store);

    push_key_event(
        &ctx,
        eframe::egui::Key::Equals,
        None,
        Modifiers::CTRL,
        Some("="),
    );
    shell.logic(&ctx, FrameEvents::default());
    assert_eq!(shell.settings().interface_scale_percent, 110);
    assert_eq!(
        shell
            .settings_form
            .draft(NumberField::InterfaceScalePercent),
        110.0
    );
    assert_settings_file_untouched(&store);
    super::harness::render_frame(&mut shell, &ctx, Vec::new());
    assert_eq!(ctx.zoom_factor(), 1.1);

    push_key_event(
        &ctx,
        eframe::egui::Key::Minus,
        None,
        Modifiers::CTRL,
        Some("-"),
    );
    shell.logic(&ctx, FrameEvents::default());
    assert_eq!(shell.settings().interface_scale_percent, 100);
    assert_eq!(
        shell
            .settings_form
            .draft(NumberField::InterfaceScalePercent),
        100.0
    );
    assert_settings_file_untouched(&store);
    super::harness::render_frame(&mut shell, &ctx, Vec::new());
    assert_eq!(ctx.zoom_factor(), 1.0);

    push_key_event(
        &ctx,
        eframe::egui::Key::Equals,
        None,
        Modifiers::CTRL,
        Some("="),
    );
    shell.logic(&ctx, FrameEvents::default());
    assert_eq!(shell.settings().interface_scale_percent, 110);
    assert_settings_file_untouched(&store);
    super::harness::render_frame(&mut shell, &ctx, Vec::new());
    assert_eq!(ctx.zoom_factor(), 1.1);
    push_key_event(
        &ctx,
        eframe::egui::Key::Num0,
        None,
        Modifiers::CTRL,
        Some("0"),
    );
    shell.logic(&ctx, FrameEvents::default());
    assert_eq!(shell.settings().interface_scale_percent, 100);
    assert_eq!(
        shell
            .settings_form
            .draft(NumberField::InterfaceScalePercent),
        100.0
    );
    assert_settings_file_untouched(&store);
    super::harness::render_frame(&mut shell, &ctx, Vec::new());
    assert_eq!(ctx.zoom_factor(), 1.0);

    shell.apply_action(&ctx, AppAction::Close);
    assert!(shell.is_hidden());
    assert_settings_persisted(&store, &Settings::default());
}

#[test]
fn multiple_settings_zoom_shortcuts_in_one_frame_apply_in_order() {
    let (_dir, store, mut shell) = saved_shell(Settings::default());
    settle_launch(&mut shell);
    let ctx = super::harness::frame_context();
    shell.logic(&ctx, FrameEvents::default());
    shell.open_settings();
    mark_settings_file_untouched(&store);

    push_key_event(
        &ctx,
        eframe::egui::Key::Equals,
        None,
        Modifiers::CTRL,
        Some("="),
    );
    push_key_event(
        &ctx,
        eframe::egui::Key::Equals,
        None,
        Modifiers::CTRL,
        Some("="),
    );
    push_key_event(
        &ctx,
        eframe::egui::Key::Minus,
        None,
        Modifiers::CTRL,
        Some("-"),
    );
    shell.logic(&ctx, FrameEvents::default());

    assert_eq!(shell.settings().interface_scale_percent, 110);
    assert_eq!(
        shell
            .settings_form
            .draft(NumberField::InterfaceScalePercent),
        110.0
    );
    assert_settings_file_untouched(&store);
    assert!(ctx.input(|input| input.events.is_empty()));
    super::harness::render_frame(&mut shell, &ctx, Vec::new());
    assert_eq!(ctx.zoom_factor(), 1.1);

    shell.apply_action(&ctx, AppAction::Close);
    assert!(shell.is_hidden());
    assert_settings_persisted(
        &store,
        &Settings {
            interface_scale_percent: 110,
            ..Settings::default()
        },
    );
}

#[test]
fn settings_zoom_shortcuts_clamp_and_do_not_rewrite_unchanged_scale() {
    for (settings, key, expected, zoom) in [
        (
            Settings {
                interface_scale_percent: 20,
                ..Settings::default()
            },
            eframe::egui::Key::Minus,
            20,
            0.2,
        ),
        (
            Settings {
                interface_scale_percent: 500,
                ..Settings::default()
            },
            eframe::egui::Key::Equals,
            500,
            5.0,
        ),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("settings.toml");
        let store = SettingsStore::at(path.clone());
        store.save(&settings).unwrap();
        let mut shell = UiShell::new(SettingsKeeper::load(Some(store.clone())));
        let ctx = super::harness::frame_context();
        shell.logic(&ctx, FrameEvents::default());
        shell.open_settings();
        std::fs::write(&path, "# untouched\n").unwrap();

        push_key_event(&ctx, key, None, Modifiers::CTRL, None);
        shell.logic(&ctx, FrameEvents::default());

        assert_eq!(shell.settings().interface_scale_percent, expected);
        assert_eq!(
            shell
                .settings_form
                .draft(NumberField::InterfaceScalePercent),
            f64::from(expected)
        );
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "# untouched\n");
        super::harness::render_frame(&mut shell, &ctx, Vec::new());
        assert_eq!(ctx.zoom_factor(), zoom);
        shell.apply_action(&ctx, AppAction::Close);
        assert!(shell.is_hidden());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "# untouched\n");
    }
}

#[test]
fn modified_settings_zoom_combos_leave_the_scale_untouched() {
    let (_dir, store, mut shell) = saved_shell(Settings {
        interface_scale_percent: 150,
        ..Settings::default()
    });
    settle_launch(&mut shell);
    let ctx = super::harness::frame_context();
    shell.apply_interface_scale(&ctx);
    super::harness::render_frame(&mut shell, &ctx, Vec::new());
    assert_eq!(ctx.zoom_factor(), 1.5);
    shell.open_settings();
    mark_settings_file_untouched(&store);

    let rejected = [
        (
            eframe::egui::Key::Equals,
            Modifiers::CTRL | Modifiers::SHIFT,
            "=",
        ),
        (eframe::egui::Key::Plus, Modifiers::CTRL, "+"),
        (
            eframe::egui::Key::Plus,
            Modifiers::CTRL | Modifiers::SHIFT,
            "+",
        ),
        (
            eframe::egui::Key::Minus,
            Modifiers::CTRL | Modifiers::SHIFT,
            "-",
        ),
        (
            eframe::egui::Key::Equals,
            Modifiers::CTRL | Modifiers::ALT,
            "=",
        ),
        (
            eframe::egui::Key::Equals,
            Modifiers {
                mac_cmd: true,
                ..Modifiers::CTRL
            },
            "=",
        ),
    ];
    for (key, modifiers, companion) in rejected {
        push_key_event(&ctx, key, None, modifiers, Some(companion));
        shell.logic(&ctx, FrameEvents::default());

        assert_eq!(
            shell.settings().interface_scale_percent,
            150,
            "{key:?} with {modifiers:?}"
        );
        assert_settings_file_untouched(&store);
        assert_eq!(
            shell
                .settings_form
                .draft(NumberField::InterfaceScalePercent),
            150.0,
            "{key:?} with {modifiers:?}"
        );
    }
    super::harness::render_frame(&mut shell, &ctx, Vec::new());
    assert_eq!(ctx.zoom_factor(), 1.5);
    shell.apply_action(&ctx, AppAction::Close);
    assert!(shell.is_hidden());
    assert_settings_file_untouched(&store);
}

#[test]
fn normal_screen_zoom_shortcuts_step_and_reset_from_both_focus_states() {
    for focus in [Focus::Filter, Focus::Gear] {
        let (_dir, store, mut shell) = saved_shell(Settings::default());
        settle_launch(&mut shell);
        let ctx = super::harness::frame_context();
        if focus == Focus::Gear {
            focus_gear(&mut shell);
        }
        mark_settings_file_untouched(&store);

        push_zoom_key(&ctx, eframe::egui::Key::Equals);
        shell.logic(&ctx, FrameEvents::default());
        assert_eq!(shell.settings().interface_scale_percent, 110, "{focus:?}");
        assert_settings_file_untouched(&store);
        super::harness::render_frame(&mut shell, &ctx, Vec::new());
        assert_eq!(ctx.zoom_factor(), 1.1, "{focus:?}");

        push_zoom_key(&ctx, eframe::egui::Key::Minus);
        shell.logic(&ctx, FrameEvents::default());
        assert_eq!(shell.settings().interface_scale_percent, 100, "{focus:?}");
        assert_settings_file_untouched(&store);
        super::harness::render_frame(&mut shell, &ctx, Vec::new());
        assert_eq!(ctx.zoom_factor(), 1.0, "{focus:?}");

        push_zoom_key(&ctx, eframe::egui::Key::Minus);
        shell.logic(&ctx, FrameEvents::default());
        assert_eq!(shell.settings().interface_scale_percent, 90, "{focus:?}");
        assert_settings_file_untouched(&store);
        super::harness::render_frame(&mut shell, &ctx, Vec::new());
        assert_eq!(ctx.zoom_factor(), 0.9, "{focus:?}");

        shell.apply_action(&ctx, AppAction::Close);
        assert!(shell.is_hidden(), "{focus:?}");
        assert_settings_persisted(
            &store,
            &Settings {
                interface_scale_percent: 90,
                ..Settings::default()
            },
        );

        let (_reset_dir, reset_store, mut reset_shell) = saved_shell(Settings {
            interface_scale_percent: 150,
            ..Settings::default()
        });
        settle_launch(&mut reset_shell);
        let reset_ctx = super::harness::frame_context();
        if focus == Focus::Gear {
            focus_gear(&mut reset_shell);
        }
        reset_shell.apply_interface_scale(&reset_ctx);
        super::harness::render_frame(&mut reset_shell, &reset_ctx, Vec::new());
        assert_eq!(reset_ctx.zoom_factor(), 1.5, "{focus:?}");
        mark_settings_file_untouched(&reset_store);

        push_zoom_key(&reset_ctx, eframe::egui::Key::Num0);
        reset_shell.logic(&reset_ctx, FrameEvents::default());
        assert_eq!(
            reset_shell.settings().interface_scale_percent,
            100,
            "{focus:?}"
        );
        assert_settings_file_untouched(&reset_store);
        super::harness::render_frame(&mut reset_shell, &reset_ctx, Vec::new());
        assert_eq!(reset_ctx.zoom_factor(), 1.0, "{focus:?}");

        reset_shell.apply_action(&reset_ctx, AppAction::Close);
        assert!(reset_shell.is_hidden(), "{focus:?}");
        assert_settings_persisted(&reset_store, &Settings::default());
    }
}

#[test]
fn exact_zoom_shortcuts_while_the_gear_is_focused_leave_focus_on_the_gear() {
    let mut shell = shell_with_two_entries();
    let ctx = super::harness::frame_context();
    shell.logic(&ctx, FrameEvents::default());
    focus_gear(&mut shell);

    for key in [
        eframe::egui::Key::Equals,
        eframe::egui::Key::Minus,
        eframe::egui::Key::Num0,
    ] {
        push_zoom_key(&ctx, key);
        shell.logic(&ctx, FrameEvents::default());

        assert_eq!(shell.keyboard.focus(), Focus::Gear, "{key:?}");
    }
}

#[test]
fn normal_screen_zoom_shortcuts_clamp_and_do_not_rewrite_unchanged_scale() {
    for (percent, key, zoom) in [
        (20, eframe::egui::Key::Minus, 0.2),
        (500, eframe::egui::Key::Equals, 5.0),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("settings.toml");
        let store = SettingsStore::at(path.clone());
        store
            .save(&Settings {
                interface_scale_percent: percent,
                ..Settings::default()
            })
            .unwrap();
        let mut shell = UiShell::new(SettingsKeeper::load(Some(store)));
        let ctx = super::harness::frame_context();
        shell.logic(&ctx, FrameEvents::default());
        super::harness::render_frame(&mut shell, &ctx, Vec::new());
        assert_eq!(ctx.zoom_factor(), zoom, "{percent}");
        std::fs::write(&path, "# untouched\n").unwrap();

        push_zoom_key(&ctx, key);
        shell.logic(&ctx, FrameEvents::default());

        assert_eq!(shell.settings().interface_scale_percent, percent);
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "# untouched\n");
        super::harness::render_frame(&mut shell, &ctx, Vec::new());
        assert_eq!(ctx.zoom_factor(), zoom, "{percent}");
        shell.apply_action(&ctx, AppAction::Close);
        assert!(shell.is_hidden());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "# untouched\n");
    }
}

#[test]
fn modified_normal_screen_zoom_combos_leave_the_scale_untouched() {
    let rejected = [
        (
            eframe::egui::Key::Equals,
            Modifiers::CTRL | Modifiers::SHIFT,
            "=",
        ),
        (eframe::egui::Key::Plus, Modifiers::CTRL, "+"),
        (
            eframe::egui::Key::Plus,
            Modifiers::CTRL | Modifiers::SHIFT,
            "+",
        ),
        (
            eframe::egui::Key::Minus,
            Modifiers::CTRL | Modifiers::SHIFT,
            "-",
        ),
        (
            eframe::egui::Key::Equals,
            Modifiers::CTRL | Modifiers::ALT,
            "=",
        ),
        (
            eframe::egui::Key::Minus,
            Modifiers::CTRL | Modifiers::ALT,
            "-",
        ),
        (
            eframe::egui::Key::Num0,
            Modifiers::CTRL | Modifiers::SHIFT,
            "0",
        ),
        (
            eframe::egui::Key::Num0,
            Modifiers::CTRL | Modifiers::ALT,
            "0",
        ),
        (
            eframe::egui::Key::Equals,
            Modifiers {
                mac_cmd: true,
                ..Modifiers::CTRL
            },
            "=",
        ),
        (
            eframe::egui::Key::Minus,
            Modifiers {
                mac_cmd: true,
                ..Modifiers::CTRL
            },
            "-",
        ),
        (
            eframe::egui::Key::Num0,
            Modifiers {
                mac_cmd: true,
                ..Modifiers::CTRL
            },
            "0",
        ),
        (eframe::egui::Key::Equals, Modifiers::MAC_CMD, "="),
    ];
    for focus in [Focus::Filter, Focus::Gear] {
        let (_dir, store, mut shell) = saved_shell(Settings {
            interface_scale_percent: 150,
            ..Settings::default()
        });
        settle_launch(&mut shell);
        let ctx = super::harness::frame_context();
        shell.apply_interface_scale(&ctx);
        super::harness::render_frame(&mut shell, &ctx, Vec::new());
        assert_eq!(ctx.zoom_factor(), 1.5, "{focus:?}");
        if focus == Focus::Gear {
            focus_gear(&mut shell);
        }
        mark_settings_file_untouched(&store);

        for (key, modifiers, companion) in rejected {
            push_key_event(&ctx, key, None, modifiers, Some(companion));
            shell.logic(&ctx, FrameEvents::default());

            assert_eq!(
                shell.settings().interface_scale_percent,
                150,
                "{focus:?}: {key:?} with {modifiers:?}"
            );
            assert_settings_file_untouched(&store);
            super::harness::render_frame(&mut shell, &ctx, Vec::new());
            assert_eq!(
                ctx.zoom_factor(),
                1.5,
                "{focus:?}: {key:?} with {modifiers:?}"
            );
        }
        shell.apply_action(&ctx, AppAction::Close);
        assert!(shell.is_hidden(), "{focus:?}");
        assert_settings_file_untouched(&store);
    }
}

#[test]
fn held_super_prevents_normal_screen_zoom_in_both_focus_states() {
    for focus in [Focus::Filter, Focus::Gear] {
        let (_dir, store, mut shell) = saved_shell(Settings {
            interface_scale_percent: 150,
            ..Settings::default()
        });
        settle_launch(&mut shell);
        let ctx = super::harness::frame_context();
        shell.apply_interface_scale(&ctx);
        super::harness::render_frame(&mut shell, &ctx, Vec::new());
        assert_eq!(ctx.zoom_factor(), 1.5, "{focus:?}");
        if focus == Focus::Gear {
            focus_gear(&mut shell);
        }
        mark_settings_file_untouched(&store);

        ctx.input_mut(|input| {
            input.keys_down.insert(eframe::egui::Key::SuperLeft);
        });
        push_key_event(
            &ctx,
            eframe::egui::Key::Equals,
            None,
            Modifiers::CTRL,
            Some("="),
        );
        shell.logic(&ctx, FrameEvents::default());
        ctx.input_mut(|input| input.keys_down.clear());

        assert_eq!(shell.settings().interface_scale_percent, 150, "{focus:?}");
        assert_settings_file_untouched(&store);
        super::harness::render_frame(&mut shell, &ctx, Vec::new());
        assert_eq!(ctx.zoom_factor(), 1.5, "{focus:?}");
        shell.apply_action(&ctx, AppAction::Close);
        assert!(shell.is_hidden(), "{focus:?}");
        assert_settings_file_untouched(&store);
    }
}

#[test]
fn a_single_normal_screen_zoom_key_press_zooms_once() {
    let (_dir, store, mut shell) = saved_shell(Settings::default());
    settle_launch(&mut shell);
    let ctx = super::harness::frame_context();
    shell.logic(&ctx, FrameEvents::default());
    super::harness::render_frame(&mut shell, &ctx, Vec::new());
    mark_settings_file_untouched(&store);

    push_zoom_key(&ctx, eframe::egui::Key::Equals);
    shell.logic(&ctx, FrameEvents::default());

    assert_eq!(shell.settings().interface_scale_percent, 110);
    assert_settings_file_untouched(&store);
    super::harness::render_frame(&mut shell, &ctx, Vec::new());
    assert_eq!(ctx.zoom_factor(), 1.1);
    assert!(!ctx.options(|options| options.zoom_with_keyboard));

    shell.apply_action(&ctx, AppAction::Close);
    assert!(shell.is_hidden());
    assert_settings_persisted(
        &store,
        &Settings {
            interface_scale_percent: 110,
            ..Settings::default()
        },
    );
}

#[test]
fn normal_screen_zoom_shortcuts_leave_the_search_and_visibility_untouched() {
    for focus in [Focus::Filter, Focus::Gear] {
        let mut shell = shell_filtered_by_a();
        let ctx = super::harness::frame_context();
        shell.apply_action(&ctx, AppAction::ToggleFilterMode);
        shell.picker.highlight_rank(1);
        let highlighted = shell.picker.highlighted().unwrap().id();
        if focus == Focus::Gear {
            focus_gear(&mut shell);
        }
        assert_eq!(shell.picker.mode(), FilterMode::Substring);
        assert_eq!(shell.picker.highlight(), Some(1));
        assert_eq!(shell.picker.highlighted().unwrap().display_text(), "alpha");

        for key in [
            eframe::egui::Key::Equals,
            eframe::egui::Key::Minus,
            eframe::egui::Key::Num0,
        ] {
            push_zoom_key(&ctx, key);
            shell.logic(&ctx, FrameEvents::default());

            assert_eq!(shell.query, "a", "{focus:?}: {key:?}");
            assert_eq!(
                result_texts(&shell),
                ["beta", "alpha"],
                "{focus:?}: {key:?}"
            );
            assert_eq!(shell.picker.highlight(), Some(1), "{focus:?}: {key:?}");
            assert_eq!(
                shell.picker.highlighted().unwrap().id(),
                highlighted,
                "{focus:?}: {key:?}"
            );
            assert_eq!(
                shell.picker.mode(),
                FilterMode::Substring,
                "{focus:?}: {key:?}"
            );
            assert_eq!(shell.keyboard.focus(), focus, "{focus:?}: {key:?}");
            assert!(!shell.settings_open(), "{focus:?}: {key:?}");
            assert!(!shell.is_hidden(), "{focus:?}: {key:?}");
            assert_eq!(hidden_commands(&ctx), 0, "{focus:?}: {key:?}");
            assert_eq!(shell.take_pending_visibility(), None, "{focus:?}: {key:?}");
        }
    }
}

#[test]
fn normal_screen_zoom_shortcut_continues_from_a_scale_edited_in_settings() {
    let (_dir, store, mut shell) = saved_shell(Settings::default());
    settle_launch(&mut shell);
    let ctx = super::harness::frame_context();
    shell.logic(&ctx, FrameEvents::default());
    shell.open_settings();
    mark_settings_file_untouched(&store);

    shell
        .settings_form
        .set_draft(NumberField::InterfaceScalePercent, 150);
    shell.handle_settings_event(
        &ctx,
        SettingsEvent::Number(NumberField::InterfaceScalePercent),
        PANES_WIDTH,
    );
    assert_eq!(shell.settings().interface_scale_percent, 150);
    assert_settings_file_untouched(&store);

    shell.close_settings();
    assert!(!shell.settings_open());
    assert_settings_file_untouched(&store);
    push_zoom_key(&ctx, eframe::egui::Key::Equals);
    shell.logic(&ctx, FrameEvents::default());
    assert_eq!(shell.settings().interface_scale_percent, 160);
    assert_settings_file_untouched(&store);
    super::harness::render_frame(&mut shell, &ctx, Vec::new());
    assert_eq!(ctx.zoom_factor(), 1.6);

    shell.open_settings();
    push_zoom_key(&ctx, eframe::egui::Key::Equals);
    shell.logic(&ctx, FrameEvents::default());
    assert_eq!(shell.settings().interface_scale_percent, 170);
    assert_eq!(
        shell
            .settings_form
            .draft(NumberField::InterfaceScalePercent),
        170.0
    );
    assert_settings_file_untouched(&store);
    super::harness::render_frame(&mut shell, &ctx, Vec::new());
    assert_eq!(ctx.zoom_factor(), 1.7);

    shell.apply_action(&ctx, AppAction::Close);
    assert!(shell.is_hidden());
    assert_settings_persisted(
        &store,
        &Settings {
            interface_scale_percent: 170,
            ..Settings::default()
        },
    );
}

#[test]
fn keybind_capture_wins_over_ctrl_equals_on_the_settings_screen() {
    let (_dir, store, mut shell) = saved_shell(Settings::default());
    settle_launch(&mut shell);
    let ctx = super::harness::frame_context();
    shell.logic(&ctx, FrameEvents::default());
    shell.open_settings();
    shell.start_capture();
    assert!(shell.capturing_keybind);
    mark_settings_file_untouched(&store);

    push_key_event(
        &ctx,
        eframe::egui::Key::Equals,
        Some(eframe::egui::Key::Equals),
        Modifiers::CTRL,
        Some("="),
    );
    shell.logic(&ctx, FrameEvents::default());

    let captured = Keybind::new(
        KeybindModifiers {
            ctrl: true,
            ..KeybindModifiers::default()
        },
        KeybindKey::Equal,
    );
    assert_eq!(shell.settings().keybind, captured);
    assert!(!shell.capturing_keybind);
    assert_eq!(shell.settings().interface_scale_percent, 100);
    assert_settings_file_untouched(&store);
    assert_eq!(
        shell
            .settings_form
            .draft(NumberField::InterfaceScalePercent),
        100.0
    );
    super::harness::render_frame(&mut shell, &ctx, Vec::new());
    assert_eq!(ctx.zoom_factor(), 1.0);

    shell.apply_action(&ctx, AppAction::Close);
    assert!(shell.is_hidden());
    assert_settings_persisted(
        &store,
        &Settings {
            keybind: captured,
            ..Settings::default()
        },
    );
}

#[test]
fn restore_defaults_applies_live_and_persists_on_hide() {
    let (_dir, store, mut shell) = saved_shell(Settings {
        interface_scale_percent: 150,
        ..Settings::default()
    });
    settle_launch(&mut shell);
    let ctx = super::harness::frame_context();
    shell.apply_interface_scale(&ctx);
    super::harness::render_frame(&mut shell, &ctx, Vec::new());
    assert_eq!(ctx.zoom_factor(), 1.5);
    shell.open_settings();
    mark_settings_file_untouched(&store);

    shell.restore_defaults(&ctx);

    assert_eq!(shell.settings(), &Settings::default());
    assert_settings_file_untouched(&store);
    assert_eq!(
        shell
            .settings_form
            .draft(NumberField::InterfaceScalePercent),
        100.0
    );
    super::harness::render_frame(&mut shell, &ctx, Vec::new());
    assert_eq!(ctx.zoom_factor(), 1.0);

    shell.apply_action(&ctx, AppAction::Close);
    assert!(shell.is_hidden());
    assert_settings_persisted(&store, &Settings::default());
}

#[test]
fn restore_defaults_resets_every_knob_and_derived_state() {
    let settings = Settings {
        max_entries: 7,
        left_pane_percent: 90,
        filter_mode: FilterMode::Substring,
        clear_filter_field: ClearFilterField::OnSelection,
        keybind: ctrl_k(),
        left_pane_metadata: true,
        right_pane_line_numbers: false,
        interface_scale_percent: 150,
        ..Settings::default()
    };
    let mut shell = UiShell::new(SettingsKeeper::new(settings, None));
    shell.open_settings();
    shell.start_capture();

    shell.restore_defaults(&eframe::egui::Context::default());

    assert_eq!(shell.settings(), &Settings::default());
    assert!(!shell.capturing_keybind);
    assert_eq!(shell.settings_form.draft(NumberField::MaxEntries), 1000.0);
    assert_eq!(
        shell.settings_form.draft(NumberField::LeftPanePercent),
        35.0
    );
    assert_eq!(
        shell
            .settings_form
            .draft(NumberField::InterfaceScalePercent),
        100.0
    );
    assert_eq!(shell.take_keybind_change().unwrap().previous, ctrl_k());
}

#[test]
fn an_out_of_range_number_is_neither_applied_nor_persisted() {
    let (_dir, store, mut shell) = saved_shell(Settings::default());
    settle_launch(&mut shell);
    let ctx = eframe::egui::Context::default();
    shell.open_settings();
    mark_settings_file_untouched(&store);

    shell.settings_form.set_draft(NumberField::WindowWidth, 100);
    shell.handle_settings_event(
        &ctx,
        SettingsEvent::Number(NumberField::WindowWidth),
        PANES_WIDTH,
    );
    assert_eq!(shell.settings().window_width, 800);
    assert!(
        shell
            .settings_form
            .validation_message(NumberField::WindowWidth)
            .is_some()
    );
    assert_settings_file_untouched(&store);

    shell.apply_action(&ctx, AppAction::Close);
    assert!(shell.is_hidden());
    assert_settings_file_untouched(&store);

    shell.logic(&ctx, summon_events(None));
    assert!(!shell.is_hidden());
    shell.open_settings();
    shell.settings_form.set_draft(NumberField::WindowWidth, 900);
    shell.handle_settings_event(
        &ctx,
        SettingsEvent::Number(NumberField::WindowWidth),
        PANES_WIDTH,
    );
    assert_eq!(shell.settings().window_width, 900);
    assert!(
        shell
            .settings_form
            .validation_message(NumberField::WindowWidth)
            .is_none()
    );
    assert_settings_file_untouched(&store);

    shell.apply_action(&ctx, AppAction::Close);
    assert!(shell.is_hidden());
    assert_settings_persisted(
        &store,
        &Settings {
            window_width: 900,
            ..Settings::default()
        },
    );
}

#[test]
fn ctrl_f_toggle_writes_the_mode_through_and_settings_close_keeps_it() {
    let mut shell = shell_filtered_by_a();
    let ctx = eframe::egui::Context::default();
    shell.picker.highlight_rank(1);
    assert_eq!(shell.picker.mode(), FilterMode::Fuzzy);
    assert_eq!(shell.settings().filter_mode, FilterMode::Fuzzy);

    shell.apply_action(&ctx, AppAction::ToggleFilterMode);

    assert_eq!(shell.picker.mode(), FilterMode::Substring);
    assert_eq!(shell.settings().filter_mode, FilterMode::Substring);
    assert_eq!(result_texts(&shell), ["beta", "alpha"]);
    assert_eq!(shell.picker.highlight(), Some(0));

    shell.open_settings();
    shell.close_settings();

    assert_eq!(shell.picker.mode(), FilterMode::Substring);
    assert_eq!(shell.settings().filter_mode, FilterMode::Substring);

    shell.apply_action(&ctx, AppAction::ToggleFilterMode);
    assert_eq!(shell.picker.mode(), FilterMode::Fuzzy);
    assert_eq!(shell.settings().filter_mode, FilterMode::Fuzzy);
}

#[test]
fn changing_filter_mode_in_settings_only_refilters_on_return() {
    let mut shell = shell_filtered_by_a();
    let ctx = eframe::egui::Context::default();
    shell.picker.highlight_rank(1);

    shell.open_settings();
    shell.handle_settings_event(
        &ctx,
        SettingsEvent::FilterMode(FilterMode::Substring),
        PANES_WIDTH,
    );

    assert_eq!(shell.settings().filter_mode, FilterMode::Substring);

    assert_eq!(shell.picker.mode(), FilterMode::Fuzzy);
    assert_eq!(shell.picker.highlight(), Some(1));

    shell.close_settings();
    assert_eq!(shell.picker.mode(), FilterMode::Substring);
    assert_eq!(result_texts(&shell), ["beta", "alpha"]);
    assert_eq!(shell.picker.highlight(), Some(0));
}

#[test]
fn the_visibility_pill_stores_its_percent_and_shows_it_in_the_form() {
    let mut shell = shell_with_two_entries();
    let ctx = eframe::egui::Context::default();
    shell.open_settings();

    shell.handle_settings_event(&ctx, SettingsEvent::RightPane(false), PANES_WIDTH);
    assert_eq!(shell.settings().left_pane_percent, 100);
    assert_eq!(
        shell.settings_form.draft(NumberField::LeftPanePercent),
        100.0
    );

    shell.handle_settings_event(&ctx, SettingsEvent::RightPane(true), PANES_WIDTH);
    assert_eq!(shell.settings().left_pane_percent, 35);
    assert_eq!(
        shell.settings_form.draft(NumberField::LeftPanePercent),
        35.0
    );
}

#[test]
fn the_line_numbers_toggle_stores_and_applies_its_value() {
    let mut shell = shell_with_two_entries();
    let ctx = eframe::egui::Context::default();
    shell.open_settings();

    shell.handle_settings_event(
        &ctx,
        SettingsEvent::RightPaneLineNumbers(false),
        PANES_WIDTH,
    );
    assert!(!shell.settings().right_pane_line_numbers);

    shell.handle_settings_event(&ctx, SettingsEvent::RightPaneLineNumbers(true), PANES_WIDTH);
    assert!(shell.settings().right_pane_line_numbers);
}

#[test]
fn the_format_inventory_toggle_stores_and_applies_its_value() {
    let mut shell = shell_with_two_entries();
    let ctx = eframe::egui::Context::default();
    shell.open_settings();
    assert!(!shell.settings().right_pane_inventory);

    shell.handle_settings_event(&ctx, SettingsEvent::RightPaneInventory(true), PANES_WIDTH);
    assert!(shell.settings().right_pane_inventory);

    shell.handle_settings_event(&ctx, SettingsEvent::RightPaneInventory(false), PANES_WIDTH);
    assert!(!shell.settings().right_pane_inventory);
}

#[test]
fn the_clear_filter_field_choice_stores_and_applies_its_value() {
    let mut shell = shell_with_two_entries();
    let ctx = eframe::egui::Context::default();
    shell.open_settings();

    shell.handle_settings_event(
        &ctx,
        SettingsEvent::ClearFilterField(ClearFilterField::Always),
        PANES_WIDTH,
    );
    assert_eq!(
        shell.settings().clear_filter_field,
        ClearFilterField::Always
    );

    shell.handle_settings_event(
        &ctx,
        SettingsEvent::ClearFilterField(ClearFilterField::OnSelection),
        PANES_WIDTH,
    );
    assert_eq!(
        shell.settings().clear_filter_field,
        ClearFilterField::OnSelection
    );
}

#[test]
fn the_settings_screen_shows_the_shipped_defaults_on_a_fresh_start() {
    let mut shell = settled_shell();
    shell.open_settings();

    assert_eq!(
        shell.settings_form.draft(NumberField::LeftPanePercent),
        35.0
    );
    assert_eq!(
        shell.settings().clear_filter_field,
        ClearFilterField::Always
    );
    assert!(!shell.settings().right_pane_inventory);
}

#[test]
fn a_tighter_entry_limit_is_enforced_when_settings_close() {
    let mut shell = shell_with_two_entries();
    shell.picker.capture(Capture::new(
        "gamma",
        RecencyTime::new(Duration::from_secs(3)),
    ));
    shell.picker.highlight_rank(1);
    let ctx = eframe::egui::Context::default();
    shell.open_settings();
    shell.settings_form.set_draft(NumberField::MaxEntries, 2);

    shell.handle_settings_event(
        &ctx,
        SettingsEvent::Number(NumberField::MaxEntries),
        PANES_WIDTH,
    );
    assert_eq!(shell.settings().max_entries, 2);
    assert_eq!(result_texts(&shell), ["gamma", "beta", "alpha"]);
    shell.close_settings();

    assert_eq!(result_texts(&shell), ["gamma", "beta"]);
    assert_eq!(shell.picker.highlighted().unwrap().display_text(), "beta");
}

#[test]
fn editing_window_size_at_150_percent_interface_scale_queues_viewport_points_and_persists_on_hide()
{
    let (_dir, store, mut shell) = saved_shell(Settings {
        interface_scale_percent: 150,
        ..Settings::default()
    });
    settle_launch(&mut shell);
    let ctx = eframe::egui::Context::default();
    seed_viewport_at_interface_scale(
        &ctx,
        ViewportGeometry::native_logical(800.0, 600.0, 1.5),
        1.5,
    );
    shell.open_settings();
    mark_settings_file_untouched(&store);

    shell.settings_form.set_draft(NumberField::WindowWidth, 900);
    shell.handle_settings_event(
        &ctx,
        SettingsEvent::Number(NumberField::WindowWidth),
        PANES_WIDTH,
    );

    assert_eq!(shell.settings().window_width, 900);
    assert_eq!(shell.settings().window_height, 600);
    assert_settings_file_untouched(&store);
    let commands = inner_size_commands(&viewport_commands(&ctx));
    assert_eq!(commands.len(), 1);
    assert_vec2_close(commands[0], vec2(600.0, 400.0));

    shell
        .settings_form
        .set_draft(NumberField::WindowHeight, 700);
    shell.handle_settings_event(
        &ctx,
        SettingsEvent::Number(NumberField::WindowHeight),
        PANES_WIDTH,
    );

    assert_eq!(shell.settings().window_width, 900);
    assert_eq!(shell.settings().window_height, 700);
    assert_settings_file_untouched(&store);
    let commands = inner_size_commands(&viewport_commands(&ctx));
    assert_eq!(commands.len(), 2);
    assert_vec2_close(commands[1], vec2(600.0, 466.666_7));

    shell.apply_action(&ctx, AppAction::Close);
    assert!(shell.is_hidden());
    assert_settings_persisted(
        &store,
        &Settings {
            interface_scale_percent: 150,
            window_width: 900,
            window_height: 700,
            ..Settings::default()
        },
    );
}

#[test]
fn restore_defaults_resizes_at_the_active_interface_scale_before_the_new_scale_applies() {
    let (_dir, store, mut shell) = saved_shell(Settings {
        interface_scale_percent: 150,
        window_width: 900,
        window_height: 700,
        ..Settings::default()
    });
    settle_launch(&mut shell);
    let ctx = eframe::egui::Context::default();
    seed_viewport_at_interface_scale(
        &ctx,
        ViewportGeometry::native_logical(900.0, 700.0, 1.5),
        1.5,
    );
    shell.open_settings();
    mark_settings_file_untouched(&store);

    shell.restore_defaults(&ctx);

    assert_eq!(shell.settings(), &Settings::default());
    assert_settings_file_untouched(&store);
    let commands = inner_size_commands(&viewport_commands(&ctx));
    assert_eq!(commands.len(), 1);
    assert_vec2_close(commands[0], vec2(533.333_3, 400.0));
    assert_eq!(ctx.zoom_factor(), 1.5);

    shell.apply_action(&ctx, AppAction::Close);
    assert!(shell.is_hidden());
    assert_settings_persisted(&store, &Settings::default());
}

#[test]
fn a_user_resize_at_150_percent_interface_scale_persists_native_logical_pixels_on_hide() {
    let (_dir, store, mut shell) = saved_shell(Settings {
        interface_scale_percent: 150,
        ..Settings::default()
    });
    settle_launch(&mut shell);
    let ctx = super::harness::frame_context();
    ctx.options_mut(|options| options.zoom_factor = 1.5);

    let baseline = run_shell_frame(
        &mut shell,
        &ctx,
        ViewportGeometry::native_logical(800.0, 600.0, 1.5),
        FrameEvents::default(),
    );
    assert!(inner_size_commands(&baseline).is_empty());
    assert_eq!(shell.settings().window_width, 800);
    assert_eq!(shell.settings().window_height, 600);
    mark_settings_file_untouched(&store);

    let resized = run_shell_frame(
        &mut shell,
        &ctx,
        ViewportGeometry::native_logical(900.0, 650.0, 1.5),
        FrameEvents::default(),
    );
    assert!(inner_size_commands(&resized).is_empty());
    assert_eq!(shell.settings().window_width, 900);
    assert_eq!(shell.settings().window_height, 650);
    assert_settings_file_untouched(&store);

    shell.apply_action(&ctx, AppAction::Close);
    assert!(shell.is_hidden());
    assert_settings_persisted(
        &store,
        &Settings {
            interface_scale_percent: 150,
            window_width: 900,
            window_height: 650,
            ..Settings::default()
        },
    );
}

#[test]
fn changing_interface_scale_at_realistic_geometry_leaves_native_size_unchanged() {
    let (_dir, store, mut shell) = saved_shell(Settings {
        interface_scale_percent: 150,
        ..Settings::default()
    });
    settle_launch(&mut shell);
    let ctx = super::harness::frame_context();
    ctx.options_mut(|options| options.zoom_factor = 1.5);

    let baseline = run_shell_frame(
        &mut shell,
        &ctx,
        ViewportGeometry::native_logical(800.0, 600.0, 1.5),
        FrameEvents::default(),
    );
    assert!(inner_size_commands(&baseline).is_empty());
    assert_eq!(shell.settings().window_width, 800);
    assert_eq!(shell.settings().window_height, 600);
    mark_settings_file_untouched(&store);

    shell.apply_action(&ctx, AppAction::Zoom(rappel_core::InterfaceScaleStep::In));
    assert_eq!(shell.settings().interface_scale_percent, 160);
    assert!(inner_size_commands(&viewport_commands(&ctx)).is_empty());
    assert_settings_file_untouched(&store);

    let after_scale = run_shell_frame(
        &mut shell,
        &ctx,
        ViewportGeometry::native_logical(800.0, 600.0, 1.6),
        FrameEvents::default(),
    );
    assert_eq!(ctx.zoom_factor(), 1.6);
    assert!(inner_size_commands(&after_scale).is_empty());
    assert_eq!(shell.settings().window_width, 800);
    assert_eq!(shell.settings().window_height, 600);
    assert_settings_file_untouched(&store);

    shell.apply_action(&ctx, AppAction::Close);
    assert!(shell.is_hidden());
    assert_settings_persisted(
        &store,
        &Settings {
            interface_scale_percent: 160,
            window_width: 800,
            window_height: 600,
            ..Settings::default()
        },
    );
}

#[test]
fn startup_with_saved_150_percent_interface_scale_preserves_native_logical_window_size() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("settings.toml");
    let store = SettingsStore::at(path.clone());
    store
        .save(&Settings {
            interface_scale_percent: 150,
            window_width: 900,
            window_height: 700,
            ..Settings::default()
        })
        .unwrap();
    let saved_file = std::fs::read_to_string(&path).unwrap();
    let mut shell = UiShell::new(SettingsKeeper::load(Some(store.clone())));
    let ctx = super::harness::frame_context();
    // The app applies the saved Interface Scale before the first pass.
    shell.apply_interface_scale(&ctx);

    let first = run_shell_frame(
        &mut shell,
        &ctx,
        ViewportGeometry::native_logical(900.0, 700.0, 1.5),
        FrameEvents::default(),
    );
    assert_eq!(ctx.zoom_factor(), 1.5);
    assert!(inner_size_commands(&first).is_empty());
    assert_eq!(shell.settings().window_width, 900);
    assert_eq!(shell.settings().window_height, 700);

    let next = run_shell_frame(
        &mut shell,
        &ctx,
        ViewportGeometry::native_logical(900.0, 700.0, 1.5),
        FrameEvents::default(),
    );
    assert_eq!(ctx.zoom_factor(), 1.5);
    assert!(inner_size_commands(&next).is_empty());
    assert_eq!(shell.settings().window_width, 900);
    assert_eq!(shell.settings().window_height, 700);
    assert_eq!(std::fs::read_to_string(&path).unwrap(), saved_file);
    assert_eq!(store.load().window_width, 900);
    assert_eq!(store.load().window_height, 700);
    assert_eq!(store.load().interface_scale_percent, 150);
}

#[test]
fn leaving_settings_writes_nothing_and_keeps_the_change_for_the_next_hide() {
    for route in ["done", "escape", "keybind", "summon"] {
        let (_dir, store, mut shell) = saved_shell(Settings::default());
        settle_launch(&mut shell);
        let ctx = super::harness::frame_context();
        shell.open_settings();
        mark_settings_file_untouched(&store);
        shell.settings_form.set_draft(NumberField::MaxEntries, 4321);
        shell.handle_settings_event(
            &ctx,
            SettingsEvent::Number(NumberField::MaxEntries),
            PANES_WIDTH,
        );
        assert_eq!(shell.settings().max_entries, 4321, "{route}");
        assert_settings_file_untouched(&store);

        match route {
            "done" => shell.handle_settings_event(&ctx, SettingsEvent::Done, PANES_WIDTH),
            "escape" => {
                push_key_event(&ctx, eframe::egui::Key::Escape, None, Modifiers::NONE, None);
                shell.logic(&ctx, FrameEvents::default());
            }
            "keybind" => {
                shell.logic(
                    &ctx,
                    FrameEvents {
                        keybind_pressed: true,
                        ..Default::default()
                    },
                );
            }
            "summon" => {
                shell.logic(
                    &ctx,
                    FrameEvents {
                        tray_clicked: true,
                        ..Default::default()
                    },
                );
            }
            other => panic!("unknown route {other}"),
        }

        assert!(!shell.settings_open(), "{route}");
        assert!(!shell.is_hidden(), "{route}");
        assert_eq!(shell.settings().max_entries, 4321, "{route}");
        assert_settings_file_untouched(&store);

        shell.apply_action(&ctx, AppAction::Close);
        assert!(shell.is_hidden(), "{route}");
        assert_settings_persisted(
            &store,
            &Settings {
                max_entries: 4321,
                ..Settings::default()
            },
        );
    }
}

#[test]
fn reconfiguring_the_hidden_picker_closes_settings_without_writing() {
    let (_dir, store, mut shell) = saved_shell(Settings::default());
    settle_launch(&mut shell);
    let ctx = super::harness::frame_context();
    shell.open_settings();
    mark_settings_file_untouched(&store);
    shell.settings_form.set_draft(NumberField::WindowWidth, 900);
    shell.handle_settings_event(
        &ctx,
        SettingsEvent::Number(NumberField::WindowWidth),
        PANES_WIDTH,
    );
    assert_eq!(shell.settings().window_width, 900);
    assert_settings_file_untouched(&store);

    shell.reconfigure_hidden_picker(&ctx);

    assert!(!shell.settings_open());
    assert_eq!(shell.settings().window_width, 900);
    assert_settings_file_untouched(&store);

    shell.apply_action(&ctx, AppAction::Close);
    assert!(shell.is_hidden());
    assert_settings_persisted(
        &store,
        &Settings {
            window_width: 900,
            ..Settings::default()
        },
    );
}

#[test]
fn restore_defaults_resets_live_settings_and_waits_for_hide_to_write() {
    let initial = Settings {
        max_entries: 17,
        left_pane_percent: 60,
        filter_mode: FilterMode::Substring,
        clear_filter_field: ClearFilterField::OnSelection,
        keybind: ctrl_k(),
        interface_scale_percent: 150,
        ..Settings::default()
    };
    let (_dir, store, mut shell) = saved_shell(initial);
    settle_launch(&mut shell);
    let ctx = super::harness::frame_context();
    shell.open_settings();
    mark_settings_file_untouched(&store);

    shell.restore_defaults(&ctx);

    assert_eq!(shell.settings(), &Settings::default());
    assert_settings_file_untouched(&store);
    assert_eq!(shell.settings_form.draft(NumberField::MaxEntries), 1000.0);
    assert_eq!(
        shell.settings_form.draft(NumberField::LeftPanePercent),
        35.0
    );
    assert_eq!(
        shell
            .settings_form
            .draft(NumberField::InterfaceScalePercent),
        100.0
    );
    assert_eq!(shell.take_keybind_change().unwrap().previous, ctrl_k());

    shell.handle_settings_event(&ctx, SettingsEvent::Done, PANES_WIDTH);
    assert!(!shell.settings_open());
    assert_settings_file_untouched(&store);

    shell.apply_action(&ctx, AppAction::Close);
    assert!(shell.is_hidden());
    assert_settings_persisted(&store, &Settings::default());
}

#[test]
fn every_hide_route_persists_dirty_settings_once() {
    for route in [
        "escape",
        "keybind",
        "close",
        "focus-loss",
        "workspace-change",
        "accepted-restore",
    ] {
        let (_dir, store, mut shell) = saved_shell(Settings::default());
        settle_launch(&mut shell);
        let ctx = super::harness::frame_context();
        if route == "accepted-restore" {
            shell.picker.capture(Capture::new(
                "alpha",
                RecencyTime::new(Duration::from_secs(1)),
            ));
            shell.picker.highlight_rank(0);
        }
        mark_settings_file_untouched(&store);

        push_zoom_key(&ctx, eframe::egui::Key::Equals);
        shell.logic(&ctx, FrameEvents::default());
        assert_eq!(shell.settings().interface_scale_percent, 110, "{route}");
        assert_settings_file_untouched(&store);

        match route {
            "escape" => {
                push_key_event(&ctx, eframe::egui::Key::Escape, None, Modifiers::NONE, None);
                shell.logic(&ctx, FrameEvents::default());
                assert_eq!(hidden_commands(&ctx), 1, "{route}");
            }
            "keybind" => {
                shell.logic(
                    &ctx,
                    FrameEvents {
                        keybind_pressed: true,
                        ..Default::default()
                    },
                );
                assert_eq!(hidden_commands(&ctx), 1, "{route}");
            }
            "close" => {
                shell.apply_action(&ctx, AppAction::Close);
                assert_eq!(hidden_commands(&ctx), 1, "{route}");
            }
            "focus-loss" => {
                shell.logic(
                    &ctx,
                    FrameEvents {
                        focus_lost: true,
                        ..Default::default()
                    },
                );
                assert_eq!(hidden_commands(&ctx), 1, "{route}");
            }
            "workspace-change" => {
                shell.logic(
                    &ctx,
                    FrameEvents {
                        workspace_changed: true,
                        ..Default::default()
                    },
                );
                assert_eq!(hidden_commands(&ctx), 1, "{route}");
            }
            "accepted-restore" => {
                press_enter(&mut shell);
                assert!(!shell.is_hidden(), "{route}");
                assert_settings_file_untouched(&store);
                let hide_ctx = deliver_restore_outcome(&mut shell, RestoreOutcome::Accepted);
                assert_eq!(hidden_commands(&hide_ctx), 1, "{route}");
            }
            other => panic!("unknown route {other}"),
        }

        assert!(shell.is_hidden(), "{route}");
        assert_eq!(shell.settings().interface_scale_percent, 110, "{route}");
        assert_settings_persisted(
            &store,
            &Settings {
                interface_scale_percent: 110,
                ..Settings::default()
            },
        );
    }
}

#[test]
fn a_hide_while_already_hidden_does_not_flush_again() {
    let (_dir, store, mut shell) = saved_shell(Settings::default());
    settle_launch(&mut shell);
    let ctx = eframe::egui::Context::default();
    mark_settings_file_untouched(&store);

    push_zoom_key(&ctx, eframe::egui::Key::Equals);
    shell.logic(&ctx, FrameEvents::default());
    assert_eq!(shell.settings().interface_scale_percent, 110);
    assert_settings_file_untouched(&store);

    shell.apply_action(&ctx, AppAction::Close);
    assert!(shell.is_hidden());
    assert_eq!(hidden_commands(&ctx), 1);
    assert_settings_persisted(
        &store,
        &Settings {
            interface_scale_percent: 110,
            ..Settings::default()
        },
    );

    mark_settings_file_untouched(&store);
    shell.apply_action(&ctx, AppAction::Zoom(rappel_core::InterfaceScaleStep::In));
    assert_eq!(shell.settings().interface_scale_percent, 120);
    assert_settings_file_untouched(&store);

    shell.apply_action(&ctx, AppAction::Close);
    shell.handle_escape(&ctx);
    shell.logic(
        &ctx,
        FrameEvents {
            focus_lost: true,
            ..Default::default()
        },
    );
    shell.logic(
        &ctx,
        FrameEvents {
            workspace_changed: true,
            ..Default::default()
        },
    );
    assert!(shell.is_hidden());
    assert_eq!(hidden_commands(&ctx), 1);
    assert_settings_file_untouched(&store);

    shell.logic(&ctx, summon_events(None));
    assert!(!shell.is_hidden());
    assert_settings_file_untouched(&store);
    shell.apply_action(&ctx, AppAction::Close);
    assert!(shell.is_hidden());
    assert_eq!(hidden_commands(&ctx), 2);
    assert_settings_persisted(
        &store,
        &Settings {
            interface_scale_percent: 120,
            ..Settings::default()
        },
    );
}

#[test]
fn a_failed_hide_flush_logs_once_keeps_values_and_retries_on_the_next_hide() {
    let (_dir, blocker, store, mut shell) = failing_store_shell(Settings::default());
    let ctx = super::harness::frame_context();
    shell.open_settings();
    shell
        .settings_form
        .set_draft(NumberField::InterfaceScalePercent, 150);
    shell.handle_settings_event(
        &ctx,
        SettingsEvent::Number(NumberField::InterfaceScalePercent),
        PANES_WIDTH,
    );
    assert_eq!(shell.settings().interface_scale_percent, 150);
    assert!(!store.path().exists());

    let (subscriber, messages) = super::harness::RecordingSubscriber::new();
    tracing::subscriber::with_default(subscriber, || {
        shell.apply_action(&ctx, AppAction::Close);
        assert!(shell.is_hidden());
        assert_eq!(shell.settings().interface_scale_percent, 150);
        assert!(!store.path().exists());
        assert_eq!(std::fs::read_to_string(&blocker).unwrap(), "block");

        std::fs::remove_file(&blocker).unwrap();
        assert!(!store.path().exists());

        shell.logic(&ctx, summon_events(None));
        assert!(!shell.is_hidden());
        assert!(!store.path().exists());

        shell.apply_action(&ctx, AppAction::Close);
        assert!(shell.is_hidden());
        assert_eq!(shell.settings().interface_scale_percent, 150);
    });

    let messages = messages.lock().unwrap();
    assert_eq!(messages.len(), 1, "{messages:?}");
    assert!(
        messages[0].starts_with("could not persist settings"),
        "{messages:?}"
    );
    assert!(store.path().exists());
    assert_settings_persisted(
        &store,
        &Settings {
            interface_scale_percent: 150,
            ..Settings::default()
        },
    );
}

#[test]
fn normal_screen_filter_mode_pane_drag_and_zoom_persist_on_hide() {
    let (_dir, store, mut shell) = saved_shell(Settings::default());
    settle_launch(&mut shell);
    let ctx = super::harness::frame_context();
    mark_settings_file_untouched(&store);

    push_key_event(&ctx, eframe::egui::Key::F, None, Modifiers::CTRL, Some("f"));
    shell.logic(&ctx, FrameEvents::default());
    assert_eq!(shell.picker.mode(), FilterMode::Substring);
    assert_eq!(shell.settings().filter_mode, FilterMode::Substring);
    assert_settings_file_untouched(&store);

    shell.handle_gesture(
        &ctx,
        PaneGesture::DragStart(Grip::Edge),
        PANES_LEFT,
        PANES_WIDTH,
    );
    shell.handle_gesture(
        &ctx,
        PaneGesture::Drag(Grip::Edge, 400.0),
        PANES_LEFT,
        PANES_WIDTH,
    );
    shell.handle_gesture(
        &ctx,
        PaneGesture::DragEnd(Grip::Edge),
        PANES_LEFT,
        PANES_WIDTH,
    );
    assert_eq!(shell.settings().left_pane_percent, 50);
    assert_settings_file_untouched(&store);

    push_zoom_key(&ctx, eframe::egui::Key::Equals);
    shell.logic(&ctx, FrameEvents::default());
    assert_eq!(shell.settings().interface_scale_percent, 110);
    assert_settings_file_untouched(&store);

    shell.apply_action(&ctx, AppAction::Close);
    assert!(shell.is_hidden());
    assert_eq!(hidden_commands(&ctx), 1);
    assert_settings_persisted(
        &store,
        &Settings {
            filter_mode: FilterMode::Substring,
            left_pane_percent: 50,
            interface_scale_percent: 110,
            ..Settings::default()
        },
    );
}

#[test]
fn unchanged_settings_and_a_default_restore_write_nothing_on_hide() {
    let (_dir, store, mut shell) = saved_shell(Settings::default());
    settle_launch(&mut shell);
    let ctx = super::harness::frame_context();
    shell.open_settings();
    mark_settings_file_untouched(&store);

    shell.settings_form.set_draft(NumberField::MaxEntries, 1000);
    shell.handle_settings_event(
        &ctx,
        SettingsEvent::Number(NumberField::MaxEntries),
        PANES_WIDTH,
    );
    shell.restore_defaults(&ctx);
    assert_eq!(shell.settings(), &Settings::default());
    assert_settings_file_untouched(&store);

    shell.handle_settings_event(&ctx, SettingsEvent::Done, PANES_WIDTH);
    assert!(!shell.settings_open());

    push_zoom_key(&ctx, eframe::egui::Key::Num0);
    shell.logic(&ctx, FrameEvents::default());
    assert_eq!(shell.settings().interface_scale_percent, 100);
    assert_settings_file_untouched(&store);

    shell.apply_action(&ctx, AppAction::Close);
    assert!(shell.is_hidden());
    assert_eq!(hidden_commands(&ctx), 1);
    assert_settings_file_untouched(&store);
}

#[test]
fn multiple_pre_hide_edits_coalesce_into_one_final_write_at_hide() {
    let (_dir, store, mut shell) = saved_shell(Settings::default());
    settle_launch(&mut shell);
    let ctx = super::harness::frame_context();
    shell.open_settings();
    mark_settings_file_untouched(&store);

    for entries in [20_i64, 30] {
        shell
            .settings_form
            .set_draft(NumberField::MaxEntries, entries);
        shell.handle_settings_event(
            &ctx,
            SettingsEvent::Number(NumberField::MaxEntries),
            PANES_WIDTH,
        );
        assert_eq!(shell.settings().max_entries, entries as u32);
        assert_settings_file_untouched(&store);
    }

    shell.handle_settings_event(
        &ctx,
        SettingsEvent::FilterMode(FilterMode::Substring),
        PANES_WIDTH,
    );
    assert_eq!(shell.settings().filter_mode, FilterMode::Substring);
    assert_eq!(shell.settings().max_entries, 30);
    assert_settings_file_untouched(&store);

    shell.close_settings();
    assert!(!shell.settings_open());
    assert_settings_file_untouched(&store);

    shell.apply_action(&ctx, AppAction::Close);
    assert!(shell.is_hidden());
    assert_settings_persisted(
        &store,
        &Settings {
            max_entries: 30,
            filter_mode: FilterMode::Substring,
            ..Settings::default()
        },
    );
    let text = std::fs::read_to_string(store.path()).unwrap();
    assert!(
        !text.contains("max_entries = 20"),
        "an intermediate edit reached the file: {text}"
    );
}
