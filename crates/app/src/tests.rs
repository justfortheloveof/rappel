use std::fs;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use eframe::egui::{Event, pos2, vec2};

use super::diagnostics_fixture::{TempDir, diagnostics_writer};
use super::focus_lost;

#[test]
fn window_deactivation_is_a_focus_loss() {
    assert!(focus_lost(&[Event::WindowFocused(false)]));
}

#[test]
fn focus_loss_is_found_among_duplicates_and_other_events() {
    let events = [
        Event::WindowFocused(true),
        Event::PointerMoved(pos2(1.0, 2.0)),
        Event::WindowFocused(false),
        Event::WindowFocused(false),
        Event::PointerButton {
            pos: pos2(3.0, 4.0),
            button: eframe::egui::PointerButton::Primary,
            pressed: true,
            modifiers: eframe::egui::Modifiers::NONE,
        },
    ];

    assert!(focus_lost(&events));
}

#[test]
fn activation_empty_and_unrelated_events_are_not_a_focus_loss() {
    assert!(!focus_lost(&[]));
    assert!(!focus_lost(&[Event::WindowFocused(true)]));
    assert!(!focus_lost(&[
        Event::PointerMoved(pos2(1.0, 2.0)),
        Event::WindowFocused(true),
    ]));
}

use eframe::egui::{
    Key, Modifiers, PointerButton, Pos2, RawInput, Rect, RequestRepaintInfo, Shape,
    ViewportCommand, ViewportId,
};
use rappel_core::{
    CapturedContent, CursorMonitor, Keybind, KeybindChange, KeybindKey, KeybindModifiers,
    KeybindRegistration, NativeShell, RestoreOutcome, SettingChange, Settings, SettingsKeeper,
    SettingsStore, ShellError, SizeBudget, WorkArea,
};
use rappel_ui_shell::UiShell;

use super::fake_shell::{DrainCounts, FakeShell, ShutdownSettings};
use super::root_window::{FakeWindowPort, PhysicalPoint, RootWindow, WindowCall, WindowHandle};
use super::{App, build_app};

#[derive(Clone, Debug)]
struct PaintedText {
    text: String,
    centre: Pos2,
    left: f32,
}

fn app_painted_texts(ui: &eframe::egui::Ui) -> Vec<PaintedText> {
    let mut texts = Vec::new();
    ui.painter().for_each_shape(|clipped| {
        if let Shape::Text(shape) = &clipped.shape {
            let rect = shape.galley.rect;
            let centre = rect.center();
            texts.push(PaintedText {
                text: shape.galley.job.text.clone(),
                centre: pos2(shape.pos.x + centre.x, shape.pos.y + centre.y),
                left: shape.pos.x + rect.left(),
            });
        }
    });
    texts
}

fn app_window_rect() -> Rect {
    Rect::from_min_size(pos2(0.0, 0.0), vec2(800.0, 600.0))
}

struct AppFrame {
    texts: Vec<PaintedText>,
    commands: Vec<ViewportCommand>,
}

fn app_test_context() -> (eframe::egui::Context, Arc<Mutex<Vec<RequestRepaintInfo>>>) {
    let ctx = eframe::egui::Context::default();
    rappel_ui_shell::install_fonts(&ctx);
    rappel_ui_shell::install_style(&ctx);
    rappel_ui_shell::install_input_options(&ctx);
    let repaints = Arc::new(Mutex::new(Vec::new()));
    let observer = Arc::clone(&repaints);
    ctx.set_repaint_observer(move |info| {
        observer.lock().unwrap().push(info);
    });
    (ctx, repaints)
}

fn run_app_frame<S: NativeShell>(
    app: &mut App<S>,
    ctx: &eframe::egui::Context,
    events: Vec<Event>,
) -> AppFrame {
    let rect = app_window_rect();
    let mut raw = RawInput {
        screen_rect: Some(rect),
        events,
        ..Default::default()
    };
    let info = raw
        .viewports
        .get_mut(&ViewportId::ROOT)
        .expect("the root viewport");
    info.inner_rect = Some(rect);
    info.outer_rect = Some(rect);
    info.native_pixels_per_point = Some(1.0);
    let mut texts = Vec::new();
    let output = ctx.run_ui(raw, |ui| {
        app.frame_logic(ui.ctx());
        app.frame_ui(ui);
        texts = app_painted_texts(ui);
    });
    let commands = output
        .viewport_output
        .get(&ViewportId::ROOT)
        .map(|viewport| {
            viewport
                .commands
                .iter()
                .filter(|command| !matches!(command, ViewportCommand::SetTheme(_)))
                .cloned()
                .collect()
        })
        .unwrap_or_default();
    output.drop_without_applying_deltas();
    AppFrame { texts, commands }
}

fn settled_app() -> (eframe::egui::Context, App<FakeShell>, AppFrame) {
    let (ctx, _repaints) = app_test_context();
    let mut app = App::new(UiShell::new(SettingsKeeper::load(None)), FakeShell::new());
    let initial = run_app_frame(&mut app, &ctx, Vec::new());
    (ctx, app, initial)
}

fn hidden_app_with_port(ctx: &eframe::egui::Context) -> (App<FakeShell>, FakeWindowPort) {
    let fake_port = FakeWindowPort::new();
    let mut app = App::new(UiShell::new(SettingsKeeper::load(None)), FakeShell::new());
    app.root_window = RootWindow::new(fake_port.clone());
    let _ = run_app_frame(&mut app, ctx, Vec::new());
    let _ = run_app_frame(&mut app, ctx, vec![Event::WindowFocused(false)]);
    assert!(app.shell.is_hidden());
    (app, fake_port)
}

fn summon_pending_picker_cloak(
    app: &mut App<FakeShell>,
    ctx: &eframe::egui::Context,
    fake_port: &FakeWindowPort,
    hwnd: WindowHandle,
) {
    fake_port.set_visibility(Some(false));
    fake_port.set_hwnd(Some(hwnd));
    fake_port.clear_calls();
    app.native.set_keybind_pressed(true);
    let _ = run_app_frame(app, ctx, Vec::new());
    assert_eq!(fake_port.calls(), vec![WindowCall::Cloak(hwnd)]);
    assert!(!app.shell.is_hidden());
}

fn hide_while_root_reports_visible(
    app: &mut App<FakeShell>,
    ctx: &eframe::egui::Context,
    fake_port: &FakeWindowPort,
) -> AppFrame {
    fake_port.set_visibility(Some(true));
    fake_port.clear_calls();
    let hidden = run_app_frame(app, ctx, vec![Event::WindowFocused(false)]);
    assert!(app.shell.is_hidden());
    assert!(visibility_commands(&hidden).contains(&false));
    assert!(fake_port.calls().is_empty(), "{:?}", fake_port.calls());
    hidden
}

fn find_app_text<'a>(texts: &'a [PaintedText], content: &str) -> &'a PaintedText {
    texts
        .iter()
        .find(|text| text.text == content)
        .unwrap_or_else(|| panic!("no painted text named {content:?}"))
}

fn find_leftmost_app_text<'a>(texts: &'a [PaintedText], content: &str) -> &'a PaintedText {
    texts
        .iter()
        .filter(|text| text.text == content)
        .min_by(|left, right| left.left.total_cmp(&right.left))
        .unwrap_or_else(|| panic!("no painted text named {content:?}"))
}

fn find_row_app_text<'a>(
    texts: &'a [PaintedText],
    row_label: &str,
    content: &str,
) -> &'a PaintedText {
    let label = find_app_text(texts, row_label);
    texts
        .iter()
        .find(|text| text.text == content && (text.centre.y - label.centre.y).abs() < 10.0)
        .unwrap_or_else(|| panic!("row {row_label:?} paints no text named {content:?}"))
}

fn click_app_at(pos: Pos2) -> Vec<Event> {
    vec![
        Event::PointerMoved(pos),
        Event::PointerButton {
            pos,
            button: PointerButton::Primary,
            pressed: true,
            modifiers: Modifiers::NONE,
        },
        Event::PointerButton {
            pos,
            button: PointerButton::Primary,
            pressed: false,
            modifiers: Modifiers::NONE,
        },
    ]
}

fn key_app_event(key: Key, physical_key: Option<Key>, modifiers: Modifiers) -> Vec<Event> {
    vec![Event::Key {
        key,
        physical_key,
        pressed: true,
        repeat: false,
        modifiers,
    }]
}

fn click_gear_to_open_settings<S: NativeShell>(
    app: &mut App<S>,
    ctx: &eframe::egui::Context,
    screen: &AppFrame,
) -> AppFrame {
    let gear = find_app_text(&screen.texts, "\u{EB51}").centre;
    let _ = run_app_frame(app, ctx, click_app_at(gear));
    let _ = run_app_frame(app, ctx, Vec::new());
    run_app_frame(app, ctx, Vec::new())
}

fn visibility_commands(frame: &AppFrame) -> Vec<bool> {
    frame
        .commands
        .iter()
        .filter_map(|command| match command {
            ViewportCommand::Visible(visible) => Some(*visible),
            _ => None,
        })
        .collect()
}

fn assert_requests_immediate_repaint(
    repaints: &Arc<Mutex<Vec<RequestRepaintInfo>>>,
    message: &str,
) {
    assert!(
        repaints
            .lock()
            .unwrap()
            .iter()
            .any(|info| info.delay == Duration::ZERO),
        "{message}"
    );
}

#[derive(Clone, Copy)]
enum VisibilityEdge {
    Workspace,
    Exposure,
    Concealment,
}

fn assert_visibility_edge_frame(before: DrainCounts, after: DrainCounts, edge: VisibilityEdge) {
    assert_eq!(
        after.workspace_change_calls,
        before.workspace_change_calls + 1
    );
    assert_eq!(after.window_exposed_calls, before.window_exposed_calls + 1);
    assert_eq!(
        after.window_concealed_calls,
        before.window_concealed_calls + 1
    );
    assert_eq!(
        after.workspace_changes_taken,
        before.workspace_changes_taken + usize::from(matches!(edge, VisibilityEdge::Workspace))
    );
    assert_eq!(
        after.window_exposures_taken,
        before.window_exposures_taken + usize::from(matches!(edge, VisibilityEdge::Exposure))
    );
    assert_eq!(
        after.window_concealments_taken,
        before.window_concealments_taken + usize::from(matches!(edge, VisibilityEdge::Concealment))
    );
}

#[test]
fn startup_starts_the_port_and_queues_keybind_registration_for_the_first_frame() {
    let (ctx, repaints) = app_test_context();
    let mut fake = FakeShell::new();
    fake.push_keybind_registration(KeybindRegistration::Failed);
    let keeper = SettingsKeeper::load(None);
    let default_budget = keeper.values().size_budget;
    let saved_keybind = keeper.values().keybind;
    let mut app = build_app(fake, keeper, &ctx);

    let starts = app.native.start_calls();
    assert_eq!(starts.len(), 1);
    assert_eq!(starts[0].size_budget, default_budget);
    assert_eq!(app.native.start_keybind_calls(), vec![saved_keybind]);
    assert_eq!(app.native.remaining_keybind_registrations(), 1);
    assert_eq!(app.native.drain_counts().keybind_registration_calls, 0);

    repaints.lock().unwrap().clear();
    let wake = starts[0].wake.clone();
    wake();
    assert_requests_immediate_repaint(
        &repaints,
        "the stored wake signal did not request an immediate repaint",
    );

    let first = run_app_frame(&mut app, &ctx, Vec::new());
    assert_eq!(app.native.remaining_keybind_registrations(), 0);
    assert_eq!(app.native.drain_counts().keybind_registrations_taken, 1);
    #[cfg(not(target_os = "windows"))]
    {
        find_app_text(&first.texts, "Settings");

        let escape = run_app_frame(
            &mut app,
            &ctx,
            key_app_event(Key::Escape, None, Modifiers::NONE),
        );
        assert_eq!(app.native.hide_count(), 0);
        assert!(!app.shell.is_hidden());
        assert!(!visibility_commands(&escape).contains(&false));
        assert!(!escape.texts.iter().any(|text| text.text == "Settings"));
    }
    #[cfg(target_os = "windows")]
    {
        assert!(app.shell.is_hidden());
        assert!(!first.texts.iter().any(|text| text.text == "Settings"));
    }
}

#[test]
fn a_start_failure_is_logged_without_skipping_keybind_registration() {
    let (ctx, _repaints) = app_test_context();
    let dir = TempDir::new("start-failure");
    let (file, subscriber) = diagnostics_writer(&dir);
    let mut failing = FakeShell::new();
    failing.set_start_error(Some(ShellError::Monitor("busy".to_string())));
    let failing_app = tracing::subscriber::with_default(subscriber, || {
        build_app(failing, SettingsKeeper::load(None), &ctx)
    });
    assert_eq!(failing_app.native.start_calls().len(), 1);
    assert_eq!(failing_app.native.start_keybind_calls().len(), 1);
    let log = fs::read_to_string(&file).unwrap();
    assert!(
        log.contains("clipboard monitor did not start: clipboard monitor: busy"),
        "{log}"
    );
}

#[test]
fn captures_drained_from_the_port_reach_history_and_stage_a_write() {
    let (ctx, mut app, _) = settled_app();

    app.native.push_capture(CapturedContent::text("alpha"));
    let capture_frame = run_app_frame(&mut app, &ctx, Vec::new());
    assert_eq!(app.native.remaining_captures(), 0);
    assert_eq!(app.native.drain_counts().captures_taken, 1);
    find_app_text(&capture_frame.texts, "alpha");

    let _ = run_app_frame(
        &mut app,
        &ctx,
        key_app_event(Key::Enter, None, Modifiers::NONE),
    );
    let writes = app.native.write_calls();
    assert_eq!(writes.len(), 1);
    assert_eq!(writes[0].content.display_text(), "alpha");
    assert_eq!(writes[0].outcome, Ok(()));
    assert_eq!(app.native.remaining_captures(), 0);
    assert_eq!(app.native.drain_counts().captures_taken, 1);
}

#[test]
fn restore_outcomes_from_the_port_promote_and_hide_through_the_port() {
    let (ctx, mut app, _) = settled_app();

    app.native.push_capture(CapturedContent::text("alpha"));
    app.native.push_capture(CapturedContent::text("beta"));
    let capture_frame = run_app_frame(&mut app, &ctx, Vec::new());
    assert_eq!(app.native.remaining_captures(), 0);
    assert!(
        find_leftmost_app_text(&capture_frame.texts, "beta")
            .centre
            .y
            < find_leftmost_app_text(&capture_frame.texts, "alpha")
                .centre
                .y
    );

    let _ = run_app_frame(
        &mut app,
        &ctx,
        key_app_event(Key::Enter, None, Modifiers::NONE),
    );
    let writes = app.native.write_calls();
    assert_eq!(writes.len(), 1);
    assert_eq!(writes[0].content.display_text(), "alpha");

    app.native.push_restore_outcome(RestoreOutcome::Accepted);
    let frame = run_app_frame(&mut app, &ctx, Vec::new());
    assert_eq!(app.native.remaining_restore_outcomes(), 0);
    assert_eq!(app.native.drain_counts().restore_outcomes_taken, 1);
    assert_eq!(app.native.hide_count(), 1);
    assert!(app.shell.is_hidden());
    assert!(
        frame
            .commands
            .iter()
            .any(|command| matches!(command, ViewportCommand::Visible(false)))
    );
    assert!(
        find_leftmost_app_text(&frame.texts, "alpha").centre.y
            < find_leftmost_app_text(&frame.texts, "beta").centre.y
    );
}

#[test]
fn focus_loss_hides_and_a_keybind_press_summons() {
    let (ctx, mut app, _) = settled_app();

    let hidden = run_app_frame(&mut app, &ctx, vec![Event::WindowFocused(false)]);
    assert_eq!(app.native.focus_lost_edges().last(), Some(&true));
    assert_eq!(app.native.hide_count(), 1);
    assert!(app.shell.is_hidden());
    assert!(
        hidden
            .commands
            .iter()
            .any(|command| matches!(command, ViewportCommand::Visible(false)))
    );

    app.native.set_keybind_pressed(true);
    let shown = run_app_frame(&mut app, &ctx, Vec::new());
    assert!(!app.native.keybind_pressed_armed());
    assert_eq!(app.native.drain_counts().keybinds_taken, 1);
    assert_eq!(app.native.summon_count(), 1);
    assert!(!app.shell.is_hidden());
    assert!(
        shown
            .commands
            .iter()
            .any(|command| matches!(command, ViewportCommand::Visible(true)))
    );
}

#[test]
fn frame_logic_restores_picker_shadow_before_shell_logic_and_schedules_logic_and_ui_repaints() {
    let (ctx, repaints) = app_test_context();
    let fake_port = FakeWindowPort::new();
    let hwnd = WindowHandle::from_raw(0x1234);
    fake_port.set_visibility(Some(false));
    fake_port.set_hwnd(Some(hwnd));
    let mut app = App::new(UiShell::new(SettingsKeeper::load(None)), FakeShell::new());
    app.root_window = RootWindow::new(fake_port.clone());
    fake_port.clear_calls();
    fake_port.set_visibility(Some(true));

    app.shell.begin_splash_launch();
    app.native.set_keybind_pressed(true);
    let _ = run_app_frame(&mut app, &ctx, Vec::new());
    assert!(app.shell.splash_repaint_delay().is_none());
    assert!(fake_port.calls().is_empty());

    fake_port.clear_calls();
    fake_port.set_visibility(Some(false));
    repaints.lock().unwrap().clear();
    let _ = run_app_frame(&mut app, &ctx, Vec::new());

    assert_eq!(
        fake_port.calls(),
        vec![
            WindowCall::SetUndecoratedShadow(true),
            WindowCall::Uncloak(hwnd),
        ]
    );
    let delays: Vec<Duration> = repaints
        .lock()
        .unwrap()
        .iter()
        .map(|info| info.delay)
        .collect();
    assert_eq!(
        delays
            .iter()
            .filter(|delay| **delay == Duration::from_millis(100))
            .count(),
        2,
        "{delays:?}"
    );

    fake_port.clear_calls();
    let _ = run_app_frame(&mut app, &ctx, Vec::new());
    assert!(
        !fake_port
            .calls()
            .iter()
            .any(|call| matches!(call, WindowCall::SetUndecoratedShadow(true)))
    );
}

#[test]
fn logic_and_ui_flushes_preserve_shell_command_order() {
    let (ctx, _repaints) = app_test_context();
    let fake_port = FakeWindowPort::new();
    let hwnd = WindowHandle::from_raw(0x1234);
    let mut app = App::new(UiShell::new(SettingsKeeper::load(None)), FakeShell::new());
    app.root_window = RootWindow::new(fake_port.clone());
    let _ = run_app_frame(&mut app, &ctx, Vec::new());
    let _ = run_app_frame(&mut app, &ctx, vec![Event::WindowFocused(false)]);
    assert!(app.shell.is_hidden());
    assert_eq!(app.native.hide_count(), 1);
    fake_port.set_visibility(Some(false));
    fake_port.set_hwnd(Some(hwnd));
    fake_port.clear_calls();

    let before = app.native.drain_counts();
    app.native.push_capture(CapturedContent::text("alpha"));
    app.native.set_keybind_pressed(true);
    app.native
        .push_keybind_registration(KeybindRegistration::Registered);
    let _ = run_app_frame(&mut app, &ctx, Vec::new());
    let after = app.native.drain_counts();

    assert_eq!(after.captures_taken, before.captures_taken + 1);
    assert_eq!(after.keybinds_taken, before.keybinds_taken + 1);
    assert_eq!(
        after.keybind_registrations_taken,
        before.keybind_registrations_taken + 1
    );
    assert_eq!(after.restore_outcomes_taken, before.restore_outcomes_taken);
    assert_eq!(app.native.summon_count(), 1);
    assert_eq!(app.native.hide_count(), 1);
    assert!(!app.shell.is_hidden());
    assert_eq!(fake_port.calls(), vec![WindowCall::Cloak(hwnd)]);
}

#[test]
fn workspace_exposure_and_concealment_edges_reach_the_ui_shell() {
    let (ctx, mut app, _) = settled_app();
    let settled = app.native.drain_counts();

    app.native.set_workspace_changed(true);
    let hidden = run_app_frame(&mut app, &ctx, Vec::new());
    let after_workspace = app.native.drain_counts();
    assert_visibility_edge_frame(settled, after_workspace, VisibilityEdge::Workspace);
    assert!(!app.native.workspace_changed_armed());
    assert_eq!(app.native.hide_count(), 1);
    assert!(app.shell.is_hidden());
    assert!(visibility_commands(&hidden).contains(&false));

    app.native.set_window_exposed(true);
    let exposed = run_app_frame(&mut app, &ctx, Vec::new());
    let after_exposed = app.native.drain_counts();
    assert_visibility_edge_frame(after_workspace, after_exposed, VisibilityEdge::Exposure);
    assert!(!app.native.window_exposed_armed());
    assert!(!app.shell.is_hidden());
    assert_eq!(app.native.summon_count(), 0);
    assert_eq!(app.native.hide_count(), 1);
    assert!(visibility_commands(&exposed).is_empty());

    app.native.set_window_concealed(true);
    let concealed = run_app_frame(&mut app, &ctx, Vec::new());
    assert_visibility_edge_frame(
        after_exposed,
        app.native.drain_counts(),
        VisibilityEdge::Concealment,
    );
    assert!(!app.native.window_concealed_armed());
    assert!(app.shell.is_hidden());
    assert_eq!(app.native.summon_count(), 0);
    assert_eq!(app.native.hide_count(), 1);
    assert!(visibility_commands(&concealed).is_empty());
}

#[test]
fn cursor_monitor_from_the_port_places_the_first_summon() {
    let (ctx, _repaints) = app_test_context();
    let mut app = App::new(UiShell::new(SettingsKeeper::load(None)), FakeShell::new());
    app.native.set_cursor_monitor(Some(CursorMonitor {
        work_area: WorkArea {
            left: 0.0,
            top: 0.0,
            right: 1920.0,
            bottom: 1032.0,
        },
        scale_factor: 1.0,
    }));
    let frame = run_app_frame(&mut app, &ctx, Vec::new());
    #[cfg(not(target_os = "windows"))]
    let expected = vec![
        ViewportCommand::OuterPosition(pos2(560.0, 216.0)),
        ViewportCommand::Visible(true),
        ViewportCommand::Focus,
    ];
    #[cfg(target_os = "windows")]
    let expected = vec![
        ViewportCommand::OuterPosition(pos2(560.0, 216.0)),
        ViewportCommand::Visible(true),
    ];
    assert_eq!(frame.commands, expected);
    assert_eq!(app.native.cursor_monitor_calls(), 1);

    let (_, none_app, none_frame) = settled_app();
    #[cfg(not(target_os = "windows"))]
    let expected = vec![ViewportCommand::Visible(true), ViewportCommand::Focus];
    #[cfg(target_os = "windows")]
    let expected = vec![ViewportCommand::Visible(true)];
    assert_eq!(none_frame.commands, expected);
    assert_eq!(none_app.native.cursor_monitor_calls(), 1);
}

#[cfg(not(target_os = "windows"))]
fn assert_non_windows_summon_shows_then_focuses(
    cursor_monitor: Option<CursorMonitor>,
    expected_commands: Vec<ViewportCommand>,
) {
    let (ctx, _repaints) = app_test_context();
    let mut app = App::new(UiShell::new(SettingsKeeper::load(None)), FakeShell::new());
    app.native.set_cursor_monitor(cursor_monitor);
    let _ = run_app_frame(&mut app, &ctx, Vec::new());

    let hidden = run_app_frame(&mut app, &ctx, vec![Event::WindowFocused(false)]);
    assert_eq!(hidden.commands, vec![ViewportCommand::Visible(false)]);
    assert_eq!(app.native.hide_count(), 1);
    assert!(app.shell.is_hidden());

    app.native.set_keybind_pressed(true);
    let shown = run_app_frame(&mut app, &ctx, Vec::new());
    assert_eq!(shown.commands, expected_commands);
    assert_eq!(app.native.summon_count(), 1);
    assert!(!app.shell.is_hidden());

    let idle = run_app_frame(&mut app, &ctx, Vec::new());
    assert!(
        !idle
            .commands
            .iter()
            .any(|command| matches!(command, ViewportCommand::Focus))
    );
    assert!(visibility_commands(&idle).is_empty());
}

#[cfg(not(target_os = "windows"))]
#[test]
fn a_non_windows_summon_after_hide_moves_shows_then_focuses() {
    assert_non_windows_summon_shows_then_focuses(
        Some(CursorMonitor {
            work_area: WorkArea {
                left: 0.0,
                top: 0.0,
                right: 1920.0,
                bottom: 1032.0,
            },
            scale_factor: 1.0,
        }),
        vec![
            ViewportCommand::OuterPosition(pos2(560.0, 216.0)),
            ViewportCommand::Visible(true),
            ViewportCommand::Focus,
        ],
    );
}

#[cfg(not(target_os = "windows"))]
#[test]
fn a_non_windows_summon_without_a_monitor_shows_then_focuses() {
    assert_non_windows_summon_shows_then_focuses(
        None,
        vec![ViewportCommand::Visible(true), ViewportCommand::Focus],
    );
}

#[test]
fn a_write_failure_logs_rejects_the_selection_and_repaints() {
    let dir = TempDir::new("write-failure-repaint");
    let (file, subscriber) = diagnostics_writer(&dir);
    let (ctx, repaints) = app_test_context();
    let mut app = App::new(UiShell::new(SettingsKeeper::load(None)), FakeShell::new());
    let _ = run_app_frame(&mut app, &ctx, Vec::new());
    app.native.push_capture(CapturedContent::text("alpha"));
    let _ = run_app_frame(&mut app, &ctx, Vec::new());
    app.native
        .set_write_error(Some(ShellError::Write("denied".to_string())));
    repaints.lock().unwrap().clear();

    tracing::subscriber::with_default(subscriber, || {
        let _ = run_app_frame(
            &mut app,
            &ctx,
            key_app_event(Key::Enter, None, Modifiers::NONE),
        );
    });

    let writes = app.native.write_calls();
    assert_eq!(writes.len(), 1);
    assert_eq!(writes[0].content.display_text(), "alpha");
    assert_eq!(
        writes[0].outcome,
        Err(ShellError::Write("denied".to_string()))
    );
    let log = fs::read_to_string(&file).unwrap();
    assert!(
        log.contains("clipboard write failed: clipboard write: denied"),
        "{log}"
    );
    assert_requests_immediate_repaint(
        &repaints,
        "the failed write did not request a zero-delay repaint",
    );

    let rejected = run_app_frame(&mut app, &ctx, Vec::new());
    assert!(!app.shell.is_hidden());
    assert_eq!(app.native.hide_count(), 0);
    assert!(
        !rejected
            .commands
            .iter()
            .any(|command| matches!(command, ViewportCommand::Visible(false)))
    );
    assert!(app.queued_restore_outcomes.is_empty());
    assert_eq!(app.native.write_calls().len(), 1);

    app.native.set_write_error(None);
    let _ = run_app_frame(
        &mut app,
        &ctx,
        key_app_event(Key::Enter, None, Modifiers::NONE),
    );
    let writes = app.native.write_calls();
    assert_eq!(writes.len(), 2);
    assert_eq!(writes[1].content.display_text(), "alpha");
    assert_eq!(writes[1].outcome, Ok(()));
}

#[test]
fn a_keybind_change_rebinds_through_the_port_and_drains_the_outcome() {
    let (ctx, mut app, initial) = settled_app();
    let settled = click_gear_to_open_settings(&mut app, &ctx, &initial);
    let field = find_app_text(&settled.texts, "ctrl+alt+h").centre;
    let _ = run_app_frame(&mut app, &ctx, click_app_at(field));
    let _ = run_app_frame(&mut app, &ctx, Vec::new());

    app.native
        .set_rebind_registration(Some(KeybindRegistration::Failed));
    let taken_before = app.native.drain_counts().keybind_registrations_taken;
    let frame = run_app_frame(
        &mut app,
        &ctx,
        key_app_event(Key::K, Some(Key::K), Modifiers::CTRL),
    );

    let current = Keybind::new(
        KeybindModifiers {
            ctrl: true,
            ..KeybindModifiers::default()
        },
        KeybindKey::KeyK,
    );
    assert_eq!(
        app.native.rebind_keybind_calls(),
        vec![KeybindChange {
            previous: Keybind::default(),
            current,
        }]
    );
    assert_eq!(
        app.native.drain_counts().keybind_registrations_taken,
        taken_before + 1
    );
    assert_eq!(app.native.remaining_keybind_registrations(), 0);
    assert_eq!(app.shell.settings().keybind, current);
    find_app_text(&frame.texts, "Required");
    find_app_text(&frame.texts, "Press a key combination…");
}

#[test]
fn a_size_budget_change_reaches_the_port_once() {
    let (ctx, mut app, initial) = settled_app();
    assert!(app.native.set_size_budget_calls().is_empty());
    let settled = click_gear_to_open_settings(&mut app, &ctx, &initial);
    assert!(app.native.set_size_budget_calls().is_empty());

    let value = find_row_app_text(&settled.texts, "Total History Size Budget", "256").centre;
    let _ = run_app_frame(&mut app, &ctx, click_app_at(value));
    assert!(app.native.set_size_budget_calls().is_empty());

    let _ = run_app_frame(&mut app, &ctx, vec![Event::Text("512".to_owned())]);
    let expected = SizeBudget::new(512 * 1024 * 1024);
    assert_eq!(app.native.set_size_budget_calls(), vec![expected]);

    let _ = run_app_frame(&mut app, &ctx, Vec::new());
    assert_eq!(app.native.set_size_budget_calls(), vec![expected]);
}

#[test]
fn a_hidden_picker_summon_cloaks_then_focuses_before_uncloaking_when_placement_lands() {
    let (ctx, repaints) = app_test_context();
    let (mut app, fake_port) = hidden_app_with_port(&ctx);
    app.native.set_cursor_monitor(Some(CursorMonitor {
        work_area: WorkArea {
            left: 0.0,
            top: 0.0,
            right: 1920.0,
            bottom: 1032.0,
        },
        scale_factor: 1.0,
    }));
    let hwnd = WindowHandle::from_raw(0x1234);
    fake_port.set_visibility(Some(false));
    fake_port.set_hwnd(Some(hwnd));
    fake_port.clear_calls();
    repaints.lock().unwrap().clear();
    ctx.set_zoom_factor(1.5);

    app.native.set_keybind_pressed(true);
    let summon = run_app_frame(&mut app, &ctx, Vec::new());

    assert_eq!(fake_port.calls(), vec![WindowCall::Cloak(hwnd)]);
    assert_eq!(app.native.summon_count(), 1);
    assert_requests_immediate_repaint(
        &repaints,
        "the picker summon did not request a zero-delay repaint",
    );
    assert!(
        summon
            .commands
            .iter()
            .any(|command| matches!(command, ViewportCommand::Visible(true)))
    );
    let placement = app
        .shell
        .picker_placement_target()
        .expect("the picker placement target");
    let target = placement.physical_position;
    assert_ne!(
        placement.viewport_position,
        pos2(target.x as f32, target.y as f32),
        "the viewport scale must differ from the physical target"
    );

    fake_port.set_visibility(Some(true));
    fake_port.set_outer_position(Some(PhysicalPoint {
        x: target.x.round() as i32,
        y: target.y.round() as i32,
    }));
    let _ = run_app_frame(&mut app, &ctx, Vec::new());
    assert_eq!(
        fake_port.calls(),
        vec![
            WindowCall::Cloak(hwnd),
            WindowCall::Focus(hwnd),
            WindowCall::Uncloak(hwnd),
        ]
    );

    fake_port.clear_calls();
    let _ = run_app_frame(&mut app, &ctx, Vec::new());
    assert!(
        !fake_port
            .calls()
            .iter()
            .any(|call| matches!(call, WindowCall::Focus(_))),
        "{:?}",
        fake_port.calls()
    );
}

#[test]
fn hiding_a_pending_picker_cloak_through_the_frame_loop_defers_the_uncloak() {
    let (ctx, _repaints) = app_test_context();
    let (mut app, fake_port) = hidden_app_with_port(&ctx);
    let hwnd = WindowHandle::from_raw(0x1234);
    summon_pending_picker_cloak(&mut app, &ctx, &fake_port, hwnd);

    hide_while_root_reports_visible(&mut app, &ctx, &fake_port);

    fake_port.set_visibility(Some(false));
    fake_port.clear_calls();
    let _ = run_app_frame(&mut app, &ctx, Vec::new());
    assert_eq!(fake_port.calls(), vec![WindowCall::Uncloak(hwnd)]);
    fake_port.clear_calls();
    let _ = run_app_frame(&mut app, &ctx, Vec::new());
    assert!(fake_port.calls().is_empty(), "{:?}", fake_port.calls());
}

#[test]
fn a_fresh_summon_resolves_a_deferred_cancel_before_recloaking_through_the_frame_loop() {
    let (ctx, repaints) = app_test_context();
    let (mut app, fake_port) = hidden_app_with_port(&ctx);
    let old_hwnd = WindowHandle::from_raw(0x1234);
    let new_hwnd = WindowHandle::from_raw(0x5678);
    summon_pending_picker_cloak(&mut app, &ctx, &fake_port, old_hwnd);

    hide_while_root_reports_visible(&mut app, &ctx, &fake_port);

    fake_port.set_visibility(Some(false));
    fake_port.set_hwnd(Some(new_hwnd));
    fake_port.clear_calls();
    repaints.lock().unwrap().clear();
    app.native.set_keybind_pressed(true);
    let _ = run_app_frame(&mut app, &ctx, Vec::new());
    assert_eq!(
        fake_port.calls(),
        vec![WindowCall::Uncloak(old_hwnd), WindowCall::Cloak(new_hwnd)]
    );
    assert_requests_immediate_repaint(
        &repaints,
        "the fresh summon did not request a zero-delay repaint",
    );
    assert!(!app.shell.is_hidden());

    fake_port.clear_calls();
    let _ = run_app_frame(&mut app, &ctx, Vec::new());
    assert_eq!(fake_port.calls(), vec![WindowCall::Uncloak(new_hwnd)]);
    fake_port.clear_calls();
    let _ = run_app_frame(&mut app, &ctx, Vec::new());
    assert!(fake_port.calls().is_empty(), "{:?}", fake_port.calls());

    fake_port.set_visibility(Some(true));
    fake_port.clear_calls();
    let _ = run_app_frame(&mut app, &ctx, Vec::new());
    assert_eq!(fake_port.calls(), vec![WindowCall::Focus(new_hwnd)]);
}

#[test]
fn exit_shuts_down_the_shell() {
    let (_, mut app, _) = settled_app();
    assert_eq!(app.native.shutdown_count(), 0);

    app.exit();

    assert_eq!(app.native.shutdown_count(), 1);
}

#[test]
fn exit_flushes_dirty_settings_before_shutdown() {
    let dir = TempDir::new("exit-flush");
    let store = SettingsStore::at(dir.0.join("settings.toml"));
    let mut keeper = SettingsKeeper::load(Some(store.clone()));
    keeper
        .apply(SettingChange::MaxEntries(4321))
        .expect("the change is valid");
    assert_eq!(store.load().max_entries, 1000);
    let mut fake = FakeShell::new();
    fake.set_shutdown_settings_probe(store.path().to_path_buf());
    let mut app = App::new(UiShell::new(keeper), fake);

    app.exit();

    assert_eq!(app.native.shutdown_count(), 1);
    let ShutdownSettings::Observed(observed) = app.native.shutdown_observed_settings() else {
        panic!("the settings file was not observed when shutdown ran");
    };
    assert_eq!(SettingsStore::parse(&observed).max_entries, 4321);
    assert_eq!(store.load().max_entries, 4321);
}

#[test]
fn exit_with_clean_settings_leaves_the_file_untouched() {
    let dir = TempDir::new("exit-clean-settings");
    let store = SettingsStore::at(dir.0.join("settings.toml"));
    store.save(&Settings::default()).unwrap();
    let mut app = App::new(
        UiShell::new(SettingsKeeper::load(Some(store.clone()))),
        FakeShell::new(),
    );
    let sentinel = "# untouched\n";
    fs::write(store.path(), sentinel).unwrap();

    app.exit();

    assert_eq!(app.native.shutdown_count(), 1);
    assert_eq!(fs::read_to_string(store.path()).unwrap(), sentinel);
}

#[test]
fn exit_logs_one_persist_error_on_a_failing_store_and_still_shuts_down() {
    let dir = TempDir::new("exit-flush-failure");
    let blocker = dir.0.join("blocked");
    fs::write(&blocker, "block").unwrap();
    let store = SettingsStore::at(blocker.join("settings.toml"));
    let mut keeper = SettingsKeeper::load(Some(store));
    keeper
        .apply(SettingChange::MaxEntries(4321))
        .expect("the change is valid");
    let (file, subscriber) = diagnostics_writer(&dir);
    let mut app = App::new(UiShell::new(keeper), FakeShell::new());

    tracing::subscriber::with_default(subscriber, || {
        app.exit();
    });

    assert_eq!(app.native.shutdown_count(), 1);
    let log = fs::read_to_string(&file).unwrap();
    let errors: Vec<_> = log
        .lines()
        .filter(|line| line.contains("could not persist settings"))
        .collect();
    assert_eq!(errors.len(), 1, "{log}");
    assert!(errors[0].contains("ERROR"), "{log}");
    assert_eq!(
        log.lines().filter(|line| line.contains("ERROR")).count(),
        1,
        "{log}"
    );
}

#[test]
fn quit_after_failed_hide_flush_retries_and_persists() {
    let dir = TempDir::new("hide-failure-then-quit");
    let blocker = dir.0.join("blocked");
    fs::write(&blocker, "block").unwrap();
    let store = SettingsStore::at(blocker.join("settings.toml"));
    let mut keeper = SettingsKeeper::load(Some(store.clone()));
    keeper
        .apply(SettingChange::MaxEntries(4321))
        .expect("the change is valid");
    let (file, subscriber) = diagnostics_writer(&dir);
    let (ctx, _repaints) = app_test_context();
    let mut app = App::new(UiShell::new(keeper), FakeShell::new());

    tracing::subscriber::with_default(subscriber, || {
        let _ = run_app_frame(&mut app, &ctx, Vec::new());
        let _ = run_app_frame(&mut app, &ctx, vec![Event::WindowFocused(false)]);
    });
    assert_eq!(app.native.hide_count(), 1);
    assert!(app.shell.is_hidden());
    assert!(!store.path().exists());
    let log = fs::read_to_string(&file).unwrap();
    assert_eq!(
        log.lines()
            .filter(|line| line.contains("could not persist settings"))
            .count(),
        1,
        "{log}"
    );

    fs::remove_file(&blocker).unwrap();
    app.exit();

    assert_eq!(app.native.shutdown_count(), 1);
    assert_eq!(store.load().max_entries, 4321);
    let log = fs::read_to_string(&file).unwrap();
    assert_eq!(
        log.lines().filter(|line| line.contains("ERROR")).count(),
        1,
        "{log}"
    );
}
