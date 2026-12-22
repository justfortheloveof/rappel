//! Launch splash shell behavior tests.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use eframe::egui::{
    Color32, ColorImage, Context, Event, RawInput, Rect, Shape, TextureId, ViewportCommand,
    ViewportId, WindowLevel, pos2, vec2,
};

use rappel_core::{
    CapturedContent, RestoreOutcome, SettingChange, Settings, SettingsKeeper, SettingsStore,
};

use crate::launch::test_support::Phase;
use crate::logo::{Logo, LogoError};

use super::harness::{
    RecordingSubscriber, click_at, find_text, frame_context, install_splash_logo, recording_logo,
    render_frame,
};
use super::*;

fn ms(millis: u64) -> Duration {
    Duration::from_millis(millis)
}

fn viewport_commands(ctx: &Context) -> Vec<ViewportCommand> {
    ctx.viewport(|viewport| viewport.commands.clone())
}

fn seed_viewport_pixels_per_point(ctx: &Context, pixels_per_point: f32) {
    ctx.input_mut(|input| {
        let info = input
            .raw
            .viewports
            .get_mut(&ViewportId::ROOT)
            .expect("the headless root viewport");
        info.native_pixels_per_point = Some(pixels_per_point);
        input.pixels_per_point = pixels_per_point;
    });
}

fn negative_cursor_monitor(scale_factor: f64) -> CursorMonitor {
    CursorMonitor {
        work_area: WorkArea {
            left: -1920.0,
            top: -200.0,
            right: 0.0,
            bottom: 880.0,
        },
        scale_factor,
    }
}

#[derive(Clone, Copy)]
struct FrameGeometry {
    inner_rect: Option<Rect>,
    native_pixels_per_point: f32,
}

impl FrameGeometry {
    fn splash(scale: f32) -> Self {
        Self {
            inner_rect: Some(Rect::from_min_size(pos2(0.0, 0.0), vec2(350.0, 184.0))),
            native_pixels_per_point: scale,
        }
    }

    fn native_logical(width: f32, height: f32, interface_scale: f32) -> Self {
        let rect = Rect::from_min_size(
            pos2(0.0, 0.0),
            vec2(width / interface_scale, height / interface_scale),
        );
        Self {
            inner_rect: Some(rect),
            native_pixels_per_point: 1.0,
        }
    }
}

#[derive(Clone, Debug)]
struct PaintedMesh {
    texture_id: TextureId,
    rect: Rect,
    vertex_colors: Vec<Color32>,
}

#[derive(Default)]
struct PaintedShapes {
    meshes: Vec<PaintedMesh>,
    texts: usize,
    rects: usize,
    others: usize,
}

fn collect_painted_shapes(ui: &mut eframe::egui::Ui) -> PaintedShapes {
    let mut painted = PaintedShapes::default();
    ui.painter().for_each_shape(|clipped| match &clipped.shape {
        Shape::Mesh(mesh) => {
            let positions: Vec<_> = mesh.vertices.iter().map(|vertex| vertex.pos).collect();
            painted.meshes.push(PaintedMesh {
                texture_id: mesh.texture_id,
                rect: Rect::from_points(&positions),
                vertex_colors: mesh.vertices.iter().map(|vertex| vertex.color).collect(),
            });
        }
        Shape::Text(_) => painted.texts += 1,
        Shape::Rect(_) => painted.rects += 1,
        _ => painted.others += 1,
    });
    painted
}

struct ObservedFrame {
    commands: Vec<ViewportCommand>,
    painted: PaintedShapes,
    clear_before_logic: bool,
    clear_after_logic: bool,
}

fn run_shell_frame_observing_clear(
    shell: &mut UiShell,
    ctx: &Context,
    geometry: FrameGeometry,
    events: FrameEvents,
) -> ObservedFrame {
    let mut raw = RawInput {
        screen_rect: geometry.inner_rect,
        ..Default::default()
    };
    if let Some(info) = raw.viewports.get_mut(&ViewportId::ROOT) {
        info.inner_rect = geometry.inner_rect;
        info.outer_rect = geometry.inner_rect;
        info.native_pixels_per_point = Some(geometry.native_pixels_per_point);
    }
    let mut events = Some(events);
    let mut clear_before_logic = false;
    let mut clear_after_logic = false;
    let mut painted = PaintedShapes::default();
    let output = ctx.run_ui(raw, |ui| {
        clear_before_logic = shell.uses_transparent_clear();
        shell.logic(ui.ctx(), events.take().unwrap_or_default());
        clear_after_logic = shell.uses_transparent_clear();
        shell.ui(ui);
        painted = collect_painted_shapes(ui);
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
    ObservedFrame {
        commands,
        painted,
        clear_before_logic,
        clear_after_logic,
    }
}

fn run_shell_frame(
    shell: &mut UiShell,
    ctx: &Context,
    geometry: FrameGeometry,
    events: FrameEvents,
) -> (Vec<ViewportCommand>, PaintedShapes) {
    let frame = run_shell_frame_observing_clear(shell, ctx, geometry, events);
    (frame.commands, frame.painted)
}

fn install_splash_loader(
    shell: &mut UiShell,
    loader: impl Fn(u32, u32) -> Result<ColorImage, LogoError> + 'static,
) {
    install_splash_logo(shell, Logo::with_loader(loader));
}

fn install_recording_splash_loader(shell: &mut UiShell) -> Arc<Mutex<Vec<[u32; 2]>>> {
    let (logo, requests) = recording_logo();
    install_splash_logo(shell, logo);
    requests
}

fn launch_shell() -> UiShell {
    let mut shell = UiShell::new(SettingsKeeper::load(None));
    shell.begin_splash_launch();
    shell
}

fn result_texts(shell: &UiShell) -> Vec<&str> {
    shell
        .picker
        .results()
        .map(|result| result.entry().display_text())
        .collect()
}

fn shell_phase(shell: &UiShell) -> Phase {
    crate::launch::test_support::phase(&shell.launch)
}

fn push_key(ctx: &Context, key: eframe::egui::Key) {
    ctx.input_mut(|input| {
        input.events.push(Event::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Modifiers::NONE,
        });
    });
}

#[test]
fn linux_fresh_shell_starts_in_picker_phase_with_normal_first_frame_summon() {
    let mut shell = UiShell::new(SettingsKeeper::load(None));
    assert_ne!(shell_phase(&shell), Phase::Splash);
    assert!(!shell.uses_transparent_clear());
    let ctx = Context::default();

    shell.logic(&ctx, FrameEvents::default());

    assert_ne!(shell_phase(&shell), Phase::Splash);
    assert!(!shell.uses_transparent_clear());
    assert!(!shell.is_hidden());
    let mut expected = vec![ViewportCommand::Visible(true)];
    expected.extend(first_frame_focus());
    assert_eq!(viewport_commands(&ctx), expected);
}

#[test]
fn begin_splash_launch_enters_splash_phase_hidden_with_no_commands() {
    let mut shell = UiShell::new(SettingsKeeper::load(None));
    let ctx = Context::default();

    shell.begin_splash_launch();

    assert_eq!(shell_phase(&shell), Phase::Splash);
    assert!(shell.uses_transparent_clear());
    assert!(shell.is_hidden());
    assert_eq!(shell.splash_repaint_delay(), None);
    assert!(viewport_commands(&ctx).is_empty());
    assert_eq!(shell.take_pending_visibility(), None);
}

#[test]
fn new_shell_and_begin_splash_launch_never_arm_shadow_restore() {
    let mut shell = UiShell::new(SettingsKeeper::load(None));
    assert!(!shell.take_pending_shadow_restore());

    shell.begin_splash_launch();
    assert!(!shell.take_pending_shadow_restore());
    assert!(!shell.take_pending_shadow_restore());
}

#[test]
fn normal_linux_shell_run_never_arms_shadow_restore() {
    let mut shell = UiShell::new(SettingsKeeper::load(None));
    let ctx = Context::default();

    shell.logic(&ctx, FrameEvents::default());

    let mut expected = vec![ViewportCommand::Visible(true)];
    expected.extend(first_frame_focus());
    assert_eq!(viewport_commands(&ctx), expected);
    assert!(!shell.take_pending_shadow_restore());
    assert!(!shell.take_pending_shadow_restore());

    let second = Context::default();
    shell.logic(&second, FrameEvents::default());
    assert!(!shell.take_pending_shadow_restore());
}

#[test]
fn running_splash_frames_never_arm_shadow_restore() {
    let mut shell = launch_shell();
    let ctx = frame_context();

    let (first_commands, _) = run_shell_frame(
        &mut shell,
        &ctx,
        FrameGeometry::splash(1.0),
        FrameEvents::default(),
    );
    assert!(first_commands.is_empty());
    assert_eq!(shell_phase(&shell), Phase::Splash);
    assert!(!shell.take_pending_shadow_restore());

    set_splash_started(&mut shell, Instant::now() - ms(600));
    let (hold_commands, _) = run_shell_frame(
        &mut shell,
        &ctx,
        FrameGeometry::splash(1.0),
        FrameEvents::default(),
    );
    assert!(hold_commands.is_empty());
    assert_eq!(shell_phase(&shell), Phase::Splash);
    assert!(!shell.take_pending_shadow_restore());
    assert!(!shell.take_pending_shadow_restore());
}

#[test]
fn first_splash_logic_pass_does_not_summon_or_change_picker_state() {
    let mut shell = launch_shell();
    let ctx = Context::default();
    let settings_before = shell.settings().clone();

    shell.logic(
        &ctx,
        FrameEvents {
            cursor_monitor: Some(CursorMonitor {
                work_area: WorkArea {
                    left: 0.0,
                    top: 0.0,
                    right: 1920.0,
                    bottom: 1032.0,
                },
                scale_factor: 1.0,
            }),
            ..Default::default()
        },
    );

    // Work area 1920x1032 has center (960, 516); the 350x184 splash at 1.0
    // sits at top-left (960 - 175, 516 - 92).
    assert_eq!(
        viewport_commands(&ctx),
        vec![ViewportCommand::OuterPosition(pos2(785.0, 424.0))]
    );
    assert_eq!(shell.take_pending_visibility(), None);
    assert_eq!(shell_phase(&shell), Phase::Splash);
    assert!(shell.is_hidden());
    assert_eq!(shell.settings(), &settings_before);
}

#[test]
fn splash_placement_centers_in_cursor_monitor_work_area_at_each_dpi() {
    // The work area has center (-960, 340). Each physical top-left is the
    // center minus half the scaled 350x184 splash, converted to viewport
    // points by the viewport's scale (equal to the monitor scale here).
    let cases = [
        (1.0_f64, pos2(-1135.0, 248.0)),
        (1.25, pos2(-943.0, 180.0)),
        (1.5, pos2(-815.0, 404.0 / 3.0)),
        (2.0, pos2(-655.0, 78.0)),
    ];

    for (scale_factor, expected) in cases {
        let mut shell = launch_shell();
        let ctx = Context::default();
        seed_viewport_pixels_per_point(&ctx, scale_factor as f32);

        shell.logic(
            &ctx,
            FrameEvents {
                cursor_monitor: Some(negative_cursor_monitor(scale_factor)),
                ..Default::default()
            },
        );

        let commands = viewport_commands(&ctx);
        assert_eq!(commands.len(), 1, "scale {scale_factor}: {commands:?}");
        match commands[0] {
            ViewportCommand::OuterPosition(position) => {
                assert_pos2_close(position, expected);
            }
            ref other => panic!("scale {scale_factor}: expected OuterPosition, got {other:?}"),
        }
    }
}

#[test]
fn splash_placement_and_paint_geometry_use_canonical_logo_logical_size() {
    let [logical_width, logical_height] = Logo::logical_size();
    assert_eq!([logical_width, logical_height], [350.0, 184.0]);
    let mut shell = launch_shell();
    let ctx = frame_context();
    let cursor_monitor = CursorMonitor {
        work_area: WorkArea {
            left: 0.0,
            top: 0.0,
            right: 1000.0,
            bottom: 600.0,
        },
        scale_factor: 1.0,
    };
    let expected_position = pos2(
        ((1000.0 - f64::from(logical_width)) / 2.0) as f32,
        ((600.0 - f64::from(logical_height)) / 2.0) as f32,
    );

    shell.logic(
        &ctx,
        FrameEvents {
            cursor_monitor: Some(cursor_monitor),
            ..Default::default()
        },
    );

    let commands = viewport_commands(&ctx);
    assert_eq!(commands.len(), 1, "{commands:?}");
    match commands[0] {
        ViewportCommand::OuterPosition(position) => {
            assert_pos2_close(position, expected_position);
        }
        ref other => panic!("expected OuterPosition, got {other:?}"),
    }

    let geometry = FrameGeometry {
        inner_rect: Some(Rect::from_min_size(
            pos2(0.0, 0.0),
            vec2(logical_width, logical_height),
        )),
        native_pixels_per_point: 1.0,
    };
    let (_, painted) = run_shell_frame(&mut shell, &ctx, geometry, FrameEvents::default());
    assert_eq!(painted.meshes.len(), 1);
    assert_eq!(
        painted.meshes[0].rect,
        Rect::from_min_size(pos2(0.0, 0.0), vec2(logical_width, logical_height))
    );
}

#[test]
fn splash_placement_runs_only_on_the_first_logic_pass() {
    let mut shell = launch_shell();
    let first = Context::default();
    seed_viewport_pixels_per_point(&first, 1.0);

    shell.logic(
        &first,
        FrameEvents {
            cursor_monitor: Some(negative_cursor_monitor(1.0)),
            ..Default::default()
        },
    );
    assert_eq!(viewport_commands(&first).len(), 1);

    let second = Context::default();
    seed_viewport_pixels_per_point(&second, 2.0);
    shell.logic(
        &second,
        FrameEvents {
            cursor_monitor: Some(negative_cursor_monitor(2.0)),
            ..Default::default()
        },
    );
    assert!(viewport_commands(&second).is_empty());
}

#[test]
fn splash_does_not_place_when_the_first_pass_had_no_cursor_monitor() {
    let mut shell = launch_shell();
    let first = Context::default();
    shell.logic(&first, FrameEvents::default());
    assert!(viewport_commands(&first).is_empty());

    let second = Context::default();
    shell.logic(
        &second,
        FrameEvents {
            cursor_monitor: Some(negative_cursor_monitor(1.0)),
            ..Default::default()
        },
    );
    assert!(viewport_commands(&second).is_empty());
}

#[test]
fn splash_without_a_cursor_monitor_sends_no_position_and_still_shows() {
    let mut shell = launch_shell();
    let ctx = frame_context();

    let (commands, painted) = run_shell_frame(
        &mut shell,
        &ctx,
        FrameGeometry::splash(1.0),
        FrameEvents::default(),
    );

    assert!(commands.is_empty());
    assert_eq!(painted.texts, 0);
    assert_eq!(painted.rects, 0);
    assert_eq!(painted.others, 0);
    assert_eq!(painted.meshes.len(), 1);
    assert_eq!(
        painted.meshes[0].rect,
        Rect::from_min_size(pos2(0.0, 0.0), vec2(350.0, 184.0))
    );
    assert_eq!(shell_phase(&shell), Phase::Splash);
    assert_eq!(shell.take_pending_visibility(), None);
}

#[test]
fn splash_placement_is_queued_by_logic_before_the_first_paint() {
    let mut shell = launch_shell();
    let ctx = frame_context();
    let mut commands_before_paint = Vec::new();
    let mut painted = PaintedShapes::default();

    let output = ctx.run_ui(RawInput::default(), |ui| {
        shell.logic(
            ui.ctx(),
            FrameEvents {
                cursor_monitor: Some(negative_cursor_monitor(1.0)),
                ..Default::default()
            },
        );
        commands_before_paint = viewport_commands(ui.ctx());
        shell.ui(ui);
        painted = collect_painted_shapes(ui);
    });
    let commands: Vec<_> = output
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

    assert_eq!(
        commands_before_paint,
        vec![ViewportCommand::OuterPosition(pos2(-1135.0, 248.0))]
    );
    assert_eq!(commands, commands_before_paint);
    assert_eq!(painted.meshes.len(), 1);
    assert_eq!(painted.texts, 0);
    assert_eq!(painted.rects, 0);
    assert_eq!(painted.others, 0);
}

#[test]
fn splash_ignores_interaction_window_and_focus_events_without_commands() {
    let mut shell = launch_shell();
    shell.query = "kept".to_owned();
    focus_gear_for_test(&mut shell);
    let ctx = Context::default();
    ctx.input_mut(|input| {
        input.events.push(Event::Text("typed".to_owned()));
    });
    push_key(&ctx, eframe::egui::Key::Escape);
    push_key(&ctx, eframe::egui::Key::Enter);
    ctx.input_mut(|input| input.events.extend(click_at(pos2(40.0, 40.0))));

    shell.logic(
        &ctx,
        FrameEvents {
            focus_lost: true,
            workspace_changed: true,
            window_exposed: true,
            window_concealed: true,
            ..Default::default()
        },
    );

    assert!(viewport_commands(&ctx).is_empty());
    assert_eq!(shell.take_pending_visibility(), None);
    assert_eq!(shell_phase(&shell), Phase::Splash);
    assert!(shell.is_hidden());
    assert_eq!(shell.query, "kept");
    assert_eq!(shell.keyboard.focus(), Focus::Gear);
    assert!(!shell.settings_open());
}

fn focus_gear_for_test(shell: &mut UiShell) {
    shell.keyboard.handle(
        rappel_core::Key::Tab,
        rappel_core::Modifiers::default(),
        rappel_core::KeyContext {
            has_highlight: true,
        },
    );
    assert_eq!(shell.keyboard.focus(), Focus::Gear);
}

#[test]
fn captures_and_restore_outcomes_land_during_splash() {
    let mut shell = launch_shell();
    let ctx = Context::default();

    shell.logic(
        &ctx,
        FrameEvents {
            captures: vec![
                CapturedContent::text("alpha"),
                CapturedContent::text("beta"),
            ],
            ..Default::default()
        },
    );
    assert_eq!(result_texts(&shell), ["beta", "alpha"]);
    assert!(viewport_commands(&ctx).is_empty());

    shell.picker.highlight_rank(1);
    shell.begin_selection(None);
    assert!(shell.take_pending_write().is_some());
    let outcome_ctx = Context::default();
    shell.logic(
        &outcome_ctx,
        FrameEvents {
            restore_outcomes: vec![RestoreOutcome::Accepted],
            ..Default::default()
        },
    );

    assert_eq!(result_texts(&shell), ["alpha", "beta"]);
    assert_eq!(shell.picker.highlight(), Some(0));
    assert!(viewport_commands(&outcome_ctx).is_empty());
    assert_eq!(shell.take_pending_visibility(), None);
    assert_eq!(shell_phase(&shell), Phase::Splash);
}

#[test]
fn quit_during_splash_sends_close() {
    let mut shell = launch_shell();
    let ctx = Context::default();

    shell.logic(
        &ctx,
        FrameEvents {
            quit_requested: true,
            ..Default::default()
        },
    );

    assert_eq!(viewport_commands(&ctx), vec![ViewportCommand::Close]);
}

#[test]
fn first_splash_ui_pass_starts_timeline_and_paints_only_logo_at_alpha_zero() {
    let mut shell = launch_shell();
    let requests = install_recording_splash_loader(&mut shell);
    let ctx = frame_context();
    let window = Rect::from_min_size(pos2(0.0, 0.0), vec2(800.0, 600.0));
    let geometry = FrameGeometry {
        inner_rect: Some(window),
        native_pixels_per_point: 1.0,
    };

    let (commands, painted) = run_shell_frame(&mut shell, &ctx, geometry, FrameEvents::default());

    assert!(commands.is_empty());
    assert_eq!(painted.texts, 0);
    assert_eq!(painted.rects, 0);
    assert_eq!(painted.others, 0);
    assert_eq!(painted.meshes.len(), 1);
    let mesh = &painted.meshes[0];
    assert_eq!(
        mesh.rect,
        Rect::from_min_size(pos2(0.0, 0.0), vec2(350.0, 184.0))
    );
    assert!(mesh.vertex_colors.iter().all(|color| color.a() == 0));
    assert_eq!(*requests.lock().unwrap(), vec![[350, 184]]);
    assert_eq!(shell.splash_repaint_delay(), Some(ms(16)));
    assert_eq!(shell_phase(&shell), Phase::Splash);
}

#[test]
fn splash_texture_is_rasterized_once_at_viewport_scale() {
    let mut shell = launch_shell();
    let requests = install_recording_splash_loader(&mut shell);
    let ctx = frame_context();

    let (_, painted) = run_shell_frame(
        &mut shell,
        &ctx,
        FrameGeometry::splash(2.0),
        FrameEvents::default(),
    );

    assert_eq!(painted.meshes.len(), 1);
    assert_eq!(
        painted.meshes[0].rect,
        Rect::from_min_size(pos2(0.0, 0.0), vec2(350.0, 184.0))
    );
    assert_eq!(*requests.lock().unwrap(), vec![[700, 368]]);
    let texture_id = painted.meshes[0].texture_id;

    let (_, second) = run_shell_frame(
        &mut shell,
        &ctx,
        FrameGeometry::splash(2.0),
        FrameEvents::default(),
    );
    assert_eq!(second.meshes.len(), 1);
    assert_eq!(second.meshes[0].texture_id, texture_id);
    assert_eq!(*requests.lock().unwrap(), vec![[700, 368]]);
}

#[test]
fn splash_texture_uses_target_monitor_scale_when_present() {
    let mut shell = launch_shell();
    let requests = install_recording_splash_loader(&mut shell);
    let ctx = frame_context();

    let (commands, painted) = run_shell_frame(
        &mut shell,
        &ctx,
        FrameGeometry::splash(2.0),
        FrameEvents {
            cursor_monitor: Some(negative_cursor_monitor(1.25)),
            ..Default::default()
        },
    );

    assert_eq!(commands.len(), 1, "{commands:?}");
    assert_eq!(painted.meshes.len(), 1);
    assert_eq!(
        painted.meshes[0].rect,
        Rect::from_min_size(pos2(0.0, 0.0), vec2(350.0, 184.0))
    );
    assert_eq!(*requests.lock().unwrap(), vec![[438, 230]]);
    let texture_id = painted.meshes[0].texture_id;

    let (second_commands, second) = run_shell_frame(
        &mut shell,
        &ctx,
        FrameGeometry::splash(2.0),
        FrameEvents {
            cursor_monitor: Some(negative_cursor_monitor(2.0)),
            ..Default::default()
        },
    );
    assert!(second_commands.is_empty());
    assert_eq!(second.meshes.len(), 1);
    assert_eq!(second.meshes[0].texture_id, texture_id);
    assert_eq!(*requests.lock().unwrap(), vec![[438, 230]]);
}

#[test]
fn splash_paints_the_logo_at_full_opacity_during_the_hold() {
    let mut shell = launch_shell();
    let ctx = frame_context();
    run_shell_frame(
        &mut shell,
        &ctx,
        FrameGeometry::splash(1.0),
        FrameEvents::default(),
    );
    set_splash_started(&mut shell, Instant::now() - ms(600));

    let (_, painted) = run_shell_frame(
        &mut shell,
        &ctx,
        FrameGeometry::splash(1.0),
        FrameEvents::default(),
    );

    assert_eq!(painted.meshes.len(), 1);
    let colors = &painted.meshes[0].vertex_colors;
    assert!(!colors.is_empty());
    assert!(colors.iter().all(|color| color.a() == 255));
}

fn set_splash_started(shell: &mut UiShell, started: Instant) {
    crate::launch::test_support::set_splash_started(&mut shell.launch, started);
}

fn saved_splash_shell(settings: Settings) -> (tempfile::TempDir, SettingsStore, UiShell) {
    let dir = tempfile::tempdir().unwrap();
    let store = SettingsStore::at(dir.path().join("settings.toml"));
    store.save(&settings).unwrap();
    let mut shell = UiShell::new(SettingsKeeper::load(Some(store.clone())));
    shell.begin_splash_launch();
    (dir, store, shell)
}

fn set_failing_logo(shell: &mut UiShell) -> Arc<AtomicUsize> {
    let attempts = Arc::new(AtomicUsize::new(0));
    let counted = Arc::clone(&attempts);
    install_splash_loader(shell, move |_, _| {
        counted.fetch_add(1, Ordering::SeqCst);
        Err(LogoError::LoadFailed("cannot rasterize".to_owned()))
    });
    attempts
}

fn saved_splash_shell_with_failing_logo(
    settings: Settings,
) -> (tempfile::TempDir, SettingsStore, UiShell) {
    let (dir, store, mut shell) = saved_splash_shell(settings);
    set_failing_logo(&mut shell);
    (dir, store, shell)
}

fn assert_no_paint(painted: &PaintedShapes) {
    assert_eq!(painted.meshes.len(), 0);
    assert_eq!(painted.texts, 0);
    assert_eq!(painted.rects, 0);
    assert_eq!(painted.others, 0);
}

fn assert_vec2_close(actual: eframe::egui::Vec2, expected: eframe::egui::Vec2) {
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

fn assert_expiry_commands(commands: &[ViewportCommand]) {
    assert_eq!(commands.len(), 4, "unexpected commands: {commands:?}");
    assert_eq!(commands[0], ViewportCommand::Visible(false));
    match commands[1] {
        ViewportCommand::InnerSize(size) => assert_vec2_close(size, vec2(900.0, 700.0)),
        ref other => panic!("expected InnerSize, got {other:?}"),
    }
    match commands[2] {
        ViewportCommand::MinInnerSize(size) => assert_vec2_close(size, vec2(500.0, 300.0)),
        ref other => panic!("expected MinInnerSize, got {other:?}"),
    }
    match commands[3] {
        ViewportCommand::WindowLevel(level) => assert_eq!(level, WindowLevel::Normal),
        ref other => panic!("expected WindowLevel, got {other:?}"),
    }
}

fn assert_shadow_restore_consumed_once(shell: &mut UiShell) {
    assert!(shell.take_pending_shadow_restore());
    assert!(!shell.take_pending_shadow_restore());
}

fn stored_splash_settings() -> Settings {
    Settings {
        window_width: 900,
        window_height: 700,
        interface_scale_percent: 150,
        ..Settings::default()
    }
}

#[test]
fn natural_expiry_hides_then_reconfigures_the_hidden_root() {
    let (dir, store, mut shell) = saved_splash_shell(stored_splash_settings());
    let requests = install_recording_splash_loader(&mut shell);
    let settings_path = dir.path().join("settings.toml");
    let saved_file = std::fs::read_to_string(&settings_path).unwrap();
    let ctx = frame_context();
    run_shell_frame(
        &mut shell,
        &ctx,
        FrameGeometry::native_logical(350.0, 184.0, 1.0),
        FrameEvents::default(),
    );
    assert_eq!(ctx.zoom_factor(), 1.0);
    assert_eq!(*requests.lock().unwrap(), vec![[350, 184]]);
    set_splash_started(&mut shell, Instant::now() - ms(2000));

    let (commands, painted) = run_shell_frame(
        &mut shell,
        &ctx,
        FrameGeometry::native_logical(350.0, 184.0, 1.0),
        FrameEvents::default(),
    );

    assert_expiry_commands(&commands);
    assert_eq!(
        shell.take_pending_visibility(),
        Some(VisibilityCommand::Hide)
    );
    assert_ne!(shell_phase(&shell), Phase::Splash);
    assert!(shell.uses_transparent_clear());
    assert!(shell.is_hidden());
    assert_eq!(shell.splash_repaint_delay(), None);
    assert_no_paint(&painted);
    assert_eq!(std::fs::read_to_string(&settings_path).unwrap(), saved_file);

    let (next_commands, next_painted) = run_shell_frame(
        &mut shell,
        &ctx,
        FrameGeometry::native_logical(350.0, 184.0, 1.5),
        FrameEvents::default(),
    );
    assert_eq!(ctx.zoom_factor(), 1.5);
    assert!(shell.uses_transparent_clear());
    assert!(next_commands.is_empty());
    assert_no_paint(&next_painted);
    assert_eq!(std::fs::read_to_string(&settings_path).unwrap(), saved_file);
    assert_eq!(store.load().window_width, 900);
    assert_eq!(store.load().window_height, 700);
    assert_eq!(store.load().interface_scale_percent, 150);
}

#[test]
fn natural_expiry_arms_shadow_restore_once_on_the_hidden_handoff_frame() {
    let (_dir, _store, mut shell) = saved_splash_shell(stored_splash_settings());
    let ctx = frame_context();
    let splash_geometry = FrameGeometry::native_logical(350.0, 184.0, 1.0);

    let (first_commands, _) =
        run_shell_frame(&mut shell, &ctx, splash_geometry, FrameEvents::default());
    assert!(first_commands.is_empty());
    assert!(!shell.take_pending_shadow_restore());

    set_splash_started(&mut shell, Instant::now() - ms(600));
    let (hold_commands, _) =
        run_shell_frame(&mut shell, &ctx, splash_geometry, FrameEvents::default());
    assert!(hold_commands.is_empty());
    assert!(!shell.take_pending_shadow_restore());

    set_splash_started(&mut shell, Instant::now() - ms(2000));
    let (expiry_commands, painted) =
        run_shell_frame(&mut shell, &ctx, splash_geometry, FrameEvents::default());
    assert_expiry_commands(&expiry_commands);
    assert_no_paint(&painted);
    assert_shadow_restore_consumed_once(&mut shell);

    let (handoff_commands, _) =
        run_shell_frame(&mut shell, &ctx, splash_geometry, FrameEvents::default());
    assert!(handoff_commands.is_empty());
    assert!(!shell.take_pending_shadow_restore());
}

#[test]
fn splash_uses_zoom_one_until_handoff_then_applies_stored_interface_scale() {
    let (dir, store, mut shell) = saved_splash_shell(stored_splash_settings());
    let requests = install_recording_splash_loader(&mut shell);
    let settings_path = dir.path().join("settings.toml");
    let saved_file = std::fs::read_to_string(&settings_path).unwrap();
    let ctx = frame_context();
    let splash_geometry = FrameGeometry {
        inner_rect: Some(Rect::from_min_size(pos2(0.0, 0.0), vec2(350.0, 184.0))),
        native_pixels_per_point: 2.0,
    };

    run_shell_frame(&mut shell, &ctx, splash_geometry, FrameEvents::default());
    assert_eq!(ctx.zoom_factor(), 1.0);
    assert_eq!(*requests.lock().unwrap(), vec![[700, 368]]);

    run_shell_frame(&mut shell, &ctx, splash_geometry, FrameEvents::default());
    assert_eq!(ctx.zoom_factor(), 1.0);

    set_splash_started(&mut shell, Instant::now() - ms(2000));
    let (expiry_commands, _) =
        run_shell_frame(&mut shell, &ctx, splash_geometry, FrameEvents::default());
    assert_expiry_commands(&expiry_commands);
    assert!(shell.uses_transparent_clear());

    run_shell_frame(
        &mut shell,
        &ctx,
        FrameGeometry::native_logical(900.0, 700.0, 1.5),
        FrameEvents::default(),
    );
    assert_eq!(ctx.zoom_factor(), 1.5);
    assert!(!shell.uses_transparent_clear());
    assert_ne!(shell_phase(&shell), Phase::Splash);
    assert_eq!(std::fs::read_to_string(&settings_path).unwrap(), saved_file);
    assert_eq!(store.load().interface_scale_percent, 150);
}

#[test]
fn splash_handoff_with_clean_settings_leaves_the_settings_file_untouched() {
    let (dir, _store, mut shell) = saved_splash_shell(stored_splash_settings());
    let settings_path = dir.path().join("settings.toml");
    let sentinel = "# untouched\n";
    std::fs::write(&settings_path, sentinel).unwrap();
    let ctx = frame_context();
    let splash_geometry = FrameGeometry::native_logical(350.0, 184.0, 1.0);

    let (first_commands, first_painted) =
        run_shell_frame(&mut shell, &ctx, splash_geometry, FrameEvents::default());
    assert!(first_commands.is_empty());
    assert_eq!(first_painted.meshes.len(), 1);
    assert_eq!(std::fs::read_to_string(&settings_path).unwrap(), sentinel);

    set_splash_started(&mut shell, Instant::now() - ms(2000));
    let (hide_commands, hide_painted) =
        run_shell_frame(&mut shell, &ctx, splash_geometry, FrameEvents::default());

    assert_expiry_commands(&hide_commands);
    assert_no_paint(&hide_painted);
    assert_eq!(
        shell.take_pending_visibility(),
        Some(VisibilityCommand::Hide)
    );
    assert!(shell.is_hidden());
    assert_eq!(std::fs::read_to_string(&settings_path).unwrap(), sentinel);
}

#[test]
fn splash_handoff_persists_dirty_settings_once() {
    let (dir, store, mut shell) = saved_splash_shell(stored_splash_settings());
    let settings_path = dir.path().join("settings.toml");
    let ctx = frame_context();
    let splash_geometry = FrameGeometry::native_logical(350.0, 184.0, 1.0);
    let handoff_geometry = FrameGeometry::native_logical(350.0, 184.0, 1.5);
    let stored_geometry = FrameGeometry::native_logical(900.0, 700.0, 1.5);

    let (first_commands, first_painted) =
        run_shell_frame(&mut shell, &ctx, splash_geometry, FrameEvents::default());
    assert!(first_commands.is_empty());
    assert_eq!(first_painted.meshes.len(), 1);

    let saved_file = std::fs::read_to_string(&settings_path).unwrap();
    shell.apply_setting(&ctx, SettingChange::WhiteSpaceHints(false));
    assert!(!shell.settings().white_space_hints);
    assert_eq!(std::fs::read_to_string(&settings_path).unwrap(), saved_file);

    set_splash_started(&mut shell, Instant::now() - ms(2000));
    let (hide_commands, hide_painted) =
        run_shell_frame(&mut shell, &ctx, splash_geometry, FrameEvents::default());

    assert_expiry_commands(&hide_commands);
    assert_eq!(
        hide_commands
            .iter()
            .filter(|command| matches!(command, ViewportCommand::Visible(false)))
            .count(),
        1,
        "the handoff sent more than one hide command: {hide_commands:?}"
    );
    assert_no_paint(&hide_painted);
    assert_eq!(
        shell.take_pending_visibility(),
        Some(VisibilityCommand::Hide)
    );
    let persisted = store.load();
    assert!(!persisted.white_space_hints);
    assert_eq!(persisted.window_width, 900);
    assert_eq!(persisted.window_height, 700);
    assert_eq!(persisted.interface_scale_percent, 150);
    assert_ne!(std::fs::read_to_string(&settings_path).unwrap(), saved_file);

    let sentinel = "# untouched after handoff\n";
    std::fs::write(&settings_path, sentinel).unwrap();
    let (handoff_commands, handoff_painted) =
        run_shell_frame(&mut shell, &ctx, handoff_geometry, FrameEvents::default());
    assert!(handoff_commands.is_empty());
    assert_no_paint(&handoff_painted);
    assert_eq!(std::fs::read_to_string(&settings_path).unwrap(), sentinel);

    let (land_commands, land_painted) =
        run_shell_frame(&mut shell, &ctx, stored_geometry, FrameEvents::default());
    assert!(land_commands.is_empty());
    assert_no_paint(&land_painted);
    assert_eq!(std::fs::read_to_string(&settings_path).unwrap(), sentinel);
}

#[test]
fn natural_expiry_closes_settings_opened_during_splash_without_saving() {
    let (dir, _store, mut shell) = saved_splash_shell(stored_splash_settings());
    let settings_path = dir.path().join("settings.toml");
    let sentinel = "# settings left untouched\n";
    std::fs::write(&settings_path, sentinel).unwrap();
    let ctx = frame_context();
    shell.open_settings();
    shell.start_capture();
    assert!(shell.settings_open());
    assert!(shell.capturing_keybind);
    run_shell_frame(
        &mut shell,
        &ctx,
        FrameGeometry::native_logical(350.0, 184.0, 1.0),
        FrameEvents::default(),
    );
    assert_eq!(std::fs::read_to_string(&settings_path).unwrap(), sentinel);
    set_splash_started(&mut shell, Instant::now() - ms(2000));

    let (commands, painted) = run_shell_frame(
        &mut shell,
        &ctx,
        FrameGeometry::native_logical(350.0, 184.0, 1.0),
        FrameEvents::default(),
    );

    assert_expiry_commands(&commands);
    assert_no_paint(&painted);
    assert!(!shell.settings_open());
    assert!(!shell.capturing_keybind);
    assert!(shell.uses_transparent_clear());
    assert_eq!(std::fs::read_to_string(&settings_path).unwrap(), sentinel);
}

#[test]
fn reconciling_does_not_treat_splash_geometry_clamped_to_the_minimum_as_landed() {
    let settings = Settings {
        window_width: *rappel_core::WINDOW_WIDTH_RANGE.start(),
        window_height: *rappel_core::WINDOW_HEIGHT_RANGE.start(),
        ..Settings::default()
    };
    let (_dir, _store, mut shell) = saved_splash_shell(settings);
    let ctx = frame_context();
    run_shell_frame(
        &mut shell,
        &ctx,
        FrameGeometry::native_logical(350.0, 184.0, 1.0),
        FrameEvents::default(),
    );
    set_splash_started(&mut shell, Instant::now() - ms(2000));
    run_shell_frame(
        &mut shell,
        &ctx,
        FrameGeometry::native_logical(350.0, 184.0, 1.0),
        FrameEvents::default(),
    );

    let (commands, painted) = run_shell_frame(
        &mut shell,
        &ctx,
        FrameGeometry::native_logical(350.0, 184.0, 1.0),
        FrameEvents::default(),
    );

    assert!(commands.is_empty());
    assert_no_paint(&painted);
    assert!(shell.uses_transparent_clear());

    let (land_commands, _) = run_shell_frame(
        &mut shell,
        &ctx,
        FrameGeometry::native_logical(500.0, 300.0, 1.0),
        FrameEvents::default(),
    );
    assert!(land_commands.is_empty());
    assert!(!shell.uses_transparent_clear());
    assert!(shell.is_hidden());
}

#[test]
fn reconciling_waits_for_stored_geometry_before_entering_hidden_picker() {
    let (dir, store, mut shell) = saved_splash_shell(stored_splash_settings());
    let settings_path = dir.path().join("settings.toml");
    let saved_file = std::fs::read_to_string(&settings_path).unwrap();
    let ctx = frame_context();
    run_shell_frame(
        &mut shell,
        &ctx,
        FrameGeometry::native_logical(350.0, 184.0, 1.0),
        FrameEvents::default(),
    );
    set_splash_started(&mut shell, Instant::now() - ms(2000));
    let (expiry_commands, expiry_painted) = run_shell_frame(
        &mut shell,
        &ctx,
        FrameGeometry::native_logical(350.0, 184.0, 1.0),
        FrameEvents::default(),
    );
    assert_expiry_commands(&expiry_commands);
    assert_eq!(
        shell.take_pending_visibility(),
        Some(VisibilityCommand::Hide)
    );
    assert_no_paint(&expiry_painted);

    let (still_commands, still_painted) = run_shell_frame(
        &mut shell,
        &ctx,
        FrameGeometry::native_logical(350.0, 184.0, 1.5),
        FrameEvents::default(),
    );
    assert!(still_commands.is_empty());
    assert!(shell.uses_transparent_clear());
    assert_ne!(shell_phase(&shell), Phase::Splash);
    assert!(shell.is_hidden());
    assert_no_paint(&still_painted);
    assert_eq!(std::fs::read_to_string(&settings_path).unwrap(), saved_file);

    let (land_commands, land_painted) = run_shell_frame(
        &mut shell,
        &ctx,
        FrameGeometry::native_logical(900.0, 700.0, 1.5),
        FrameEvents::default(),
    );
    assert!(land_commands.is_empty());
    assert_no_paint(&land_painted);
    assert!(!shell.uses_transparent_clear());
    assert_ne!(shell_phase(&shell), Phase::Splash);
    assert!(shell.is_hidden());
    assert_eq!(shell.take_pending_visibility(), None);
    assert_eq!(std::fs::read_to_string(&settings_path).unwrap(), saved_file);
    assert_eq!(store.load().window_width, 900);
    assert_eq!(store.load().window_height, 700);

    let monitor = CursorMonitor {
        work_area: WorkArea {
            left: 0.0,
            top: 0.0,
            right: 1920.0,
            bottom: 1032.0,
        },
        scale_factor: 1.0,
    };
    let (summon_commands, _) = run_shell_frame(
        &mut shell,
        &ctx,
        FrameGeometry::native_logical(900.0, 700.0, 1.5),
        FrameEvents {
            keybind_pressed: true,
            cursor_monitor: Some(monitor),
            ..Default::default()
        },
    );
    assert!(
        summon_commands
            .iter()
            .all(|command| !matches!(command, ViewportCommand::InnerSize(_)))
    );
    assert_eq!(summon_commands.len(), 2, "{summon_commands:?}");
    match summon_commands[0] {
        ViewportCommand::OuterPosition(position) => {
            assert_pos2_close(position, pos2(340.0, 166.0 / 1.5));
        }
        ref other => panic!("expected OuterPosition, got {other:?}"),
    }
    assert_eq!(summon_commands[1], ViewportCommand::Visible(true));
    assert!(!shell.is_hidden());
    assert!(!shell.uses_transparent_clear());
    assert_eq!(
        shell.take_pending_visibility(),
        Some(VisibilityCommand::Summon)
    );
    assert_eq!(std::fs::read_to_string(&settings_path).unwrap(), saved_file);
}

fn primary_cursor_monitor() -> CursorMonitor {
    CursorMonitor {
        work_area: WorkArea {
            left: 0.0,
            top: 0.0,
            right: 1920.0,
            bottom: 1032.0,
        },
        scale_factor: 1.0,
    }
}

fn assert_summon_commands(commands: &[ViewportCommand]) {
    assert_eq!(commands.len(), 2, "{commands:?}");
    match commands[0] {
        ViewportCommand::OuterPosition(position) => {
            assert_pos2_close(position, pos2(340.0, 166.0 / 1.5));
        }
        ref other => panic!("expected OuterPosition, got {other:?}"),
    }
    assert_eq!(commands[1], ViewportCommand::Visible(true));
}

#[derive(Clone, Copy, Debug)]
enum SplashCancelTrigger {
    Keybind,
    TrayClick,
}

impl SplashCancelTrigger {
    fn events(self) -> FrameEvents {
        match self {
            Self::Keybind => FrameEvents {
                keybind_pressed: true,
                ..Default::default()
            },
            Self::TrayClick => FrameEvents {
                tray_clicked: true,
                ..Default::default()
            },
        }
    }
}

#[test]
fn logo_failure_skips_splash_and_reconfigures_hidden_picker_without_summon() {
    let (dir, store, mut shell) = saved_splash_shell(stored_splash_settings());
    let attempts = set_failing_logo(&mut shell);
    let settings_path = dir.path().join("settings.toml");
    let saved_file = std::fs::read_to_string(&settings_path).unwrap();
    let ctx = frame_context();
    let splash_geometry = FrameGeometry::native_logical(350.0, 184.0, 1.0);
    let handoff_geometry = FrameGeometry::native_logical(350.0, 184.0, 1.5);
    let stored_geometry = FrameGeometry::native_logical(900.0, 700.0, 1.5);
    shell.open_settings();
    assert!(shell.settings_open());
    let (subscriber, messages) = RecordingSubscriber::new();

    let failed = tracing::subscriber::with_default(subscriber, || {
        run_shell_frame_observing_clear(
            &mut shell,
            &ctx,
            splash_geometry,
            FrameEvents {
                cursor_monitor: Some(primary_cursor_monitor()),
                ..Default::default()
            },
        )
    });

    assert!(failed.clear_before_logic);
    assert!(failed.clear_after_logic);
    assert_expiry_commands(&failed.commands);
    assert_no_paint(&failed.painted);
    assert_eq!(
        shell.take_pending_visibility(),
        Some(VisibilityCommand::Hide)
    );
    assert_ne!(shell_phase(&shell), Phase::Splash);
    assert_eq!(
        shell_phase(&shell),
        Phase::Waiting {
            summon_requested: false
        }
    );
    assert!(shell.uses_transparent_clear());
    assert!(shell.is_hidden());
    assert_eq!(shell.splash_repaint_delay(), None);
    assert!(!shell.settings_open());
    assert_eq!(std::fs::read_to_string(&settings_path).unwrap(), saved_file);
    assert_eq!(
        attempts.load(Ordering::SeqCst),
        1,
        "the failed Logo load should be attempted once"
    );
    {
        let messages = messages.lock().unwrap();
        assert_eq!(
            messages.len(),
            1,
            "the failure should log once: {messages:?}"
        );
        assert_eq!(
            messages[0], "could not load the Logo: cannot rasterize",
            "the failure log is not the neutral Logo message"
        );
    }

    let handoff =
        run_shell_frame_observing_clear(&mut shell, &ctx, handoff_geometry, FrameEvents::default());
    assert!(handoff.commands.is_empty());
    assert!(handoff.clear_before_logic);
    assert!(handoff.clear_after_logic);
    assert_no_paint(&handoff.painted);
    assert_eq!(ctx.zoom_factor(), 1.5);
    assert_eq!(
        shell_phase(&shell),
        Phase::Waiting {
            summon_requested: false
        }
    );
    assert!(shell.is_hidden());
    assert_eq!(shell.take_pending_visibility(), None);
    assert_eq!(std::fs::read_to_string(&settings_path).unwrap(), saved_file);

    let land =
        run_shell_frame_observing_clear(&mut shell, &ctx, stored_geometry, FrameEvents::default());
    assert!(land.commands.is_empty());
    assert!(land.clear_before_logic);
    assert!(!land.clear_after_logic);
    assert_no_paint(&land.painted);
    assert_eq!(shell_phase(&shell), Phase::Landed { summon: false });
    assert!(!shell.uses_transparent_clear());
    assert!(shell.is_hidden());
    assert_eq!(shell.take_pending_visibility(), None);
    assert_eq!(std::fs::read_to_string(&settings_path).unwrap(), saved_file);

    let hidden_picker =
        run_shell_frame_observing_clear(&mut shell, &ctx, stored_geometry, FrameEvents::default());
    assert!(hidden_picker.commands.is_empty());
    assert!(!hidden_picker.clear_before_logic);
    assert!(!hidden_picker.clear_after_logic);
    assert_eq!(shell_phase(&shell), Phase::Picker);
    assert!(shell.is_hidden());
    assert_eq!(shell.take_pending_visibility(), None);
    assert_eq!(attempts.load(Ordering::SeqCst), 1);
    assert_eq!(std::fs::read_to_string(&settings_path).unwrap(), saved_file);
    assert_eq!(store.load().window_width, 900);
    assert_eq!(store.load().window_height, 700);
    assert_eq!(store.load().interface_scale_percent, 150);
}

fn advance_failed_splash_to_hidden_picker(shell: &mut UiShell, ctx: &Context) {
    let splash_geometry = FrameGeometry::native_logical(350.0, 184.0, 1.0);
    let handoff_geometry = FrameGeometry::native_logical(350.0, 184.0, 1.5);
    let stored_geometry = FrameGeometry::native_logical(900.0, 700.0, 1.5);
    let failed = run_shell_frame_observing_clear(
        shell,
        ctx,
        splash_geometry,
        FrameEvents {
            cursor_monitor: Some(primary_cursor_monitor()),
            ..Default::default()
        },
    );
    assert_expiry_commands(&failed.commands);
    assert_no_paint(&failed.painted);
    let _ = run_shell_frame_observing_clear(shell, ctx, handoff_geometry, FrameEvents::default());
    let _ = run_shell_frame_observing_clear(shell, ctx, stored_geometry, FrameEvents::default());
    let hidden_picker =
        run_shell_frame_observing_clear(shell, ctx, stored_geometry, FrameEvents::default());
    assert!(hidden_picker.commands.is_empty());
    assert_eq!(shell_phase(shell), Phase::Picker);
    assert!(shell.is_hidden());
}

#[test]
fn logo_failure_arms_shadow_restore_once_on_the_hidden_handoff_frame() {
    let (_dir, _store, mut shell) = saved_splash_shell_with_failing_logo(stored_splash_settings());
    let ctx = frame_context();
    let splash_geometry = FrameGeometry::native_logical(350.0, 184.0, 1.0);
    let handoff_geometry = FrameGeometry::native_logical(350.0, 184.0, 1.5);
    let stored_geometry = FrameGeometry::native_logical(900.0, 700.0, 1.5);

    let failed = run_shell_frame_observing_clear(
        &mut shell,
        &ctx,
        splash_geometry,
        FrameEvents {
            cursor_monitor: Some(primary_cursor_monitor()),
            ..Default::default()
        },
    );
    assert_expiry_commands(&failed.commands);
    assert_no_paint(&failed.painted);
    assert_ne!(shell_phase(&shell), Phase::Splash);
    assert!(shell.is_hidden());
    assert_shadow_restore_consumed_once(&mut shell);

    let handoff =
        run_shell_frame_observing_clear(&mut shell, &ctx, handoff_geometry, FrameEvents::default());
    assert!(handoff.commands.is_empty());
    assert!(!shell.take_pending_shadow_restore());

    let land =
        run_shell_frame_observing_clear(&mut shell, &ctx, stored_geometry, FrameEvents::default());
    assert!(land.commands.is_empty());
    assert!(!shell.take_pending_shadow_restore());

    let hidden_picker =
        run_shell_frame_observing_clear(&mut shell, &ctx, stored_geometry, FrameEvents::default());
    assert!(hidden_picker.commands.is_empty());
    assert_eq!(shell_phase(&shell), Phase::Picker);
    assert!(shell.is_hidden());
    assert!(!shell.take_pending_shadow_restore());
}

#[test]
fn failed_logo_hidden_picker_is_summoned_by_keybind_or_tray_click() {
    for trigger in [SplashCancelTrigger::Keybind, SplashCancelTrigger::TrayClick] {
        let (dir, store, mut shell) =
            saved_splash_shell_with_failing_logo(stored_splash_settings());
        let settings_path = dir.path().join("settings.toml");
        let saved_file = std::fs::read_to_string(&settings_path).unwrap();
        let ctx = frame_context();
        shell
            .picker
            .capture(Capture::new("alpha", RecencyTime::new(ms(1))));
        shell
            .picker
            .capture(Capture::new("beta", RecencyTime::new(ms(2))));

        advance_failed_splash_to_hidden_picker(&mut shell, &ctx);
        let stored_geometry = FrameGeometry::native_logical(900.0, 700.0, 1.5);
        let mut events = trigger.events();
        events.cursor_monitor = Some(primary_cursor_monitor());
        let summon = run_shell_frame_observing_clear(&mut shell, &ctx, stored_geometry, events);

        assert!(!summon.clear_before_logic);
        assert!(!summon.clear_after_logic);
        assert_summon_commands(&summon.commands);
        assert!(summon.painted.texts > 0);
        assert_eq!(
            shell.take_pending_visibility(),
            Some(VisibilityCommand::Summon)
        );
        assert!(!shell.is_hidden());
        assert_eq!(shell.keyboard.focus(), Focus::Filter);
        assert_eq!(std::fs::read_to_string(&settings_path).unwrap(), saved_file);
        assert_eq!(store.load().window_width, 900);
        assert_eq!(store.load().window_height, 700);
        assert_eq!(store.load().interface_scale_percent, 150);
    }
}

#[test]
fn failed_logo_with_failed_keybind_opens_settings_on_first_summon() {
    let (_dir, _store, mut shell) = saved_splash_shell_with_failing_logo(stored_splash_settings());
    let ctx = frame_context();
    shell.report_keybind_registration(KeybindRegistration::Failed);
    assert!(!shell.settings_open());

    advance_failed_splash_to_hidden_picker(&mut shell, &ctx);
    assert!(!shell.settings_open());

    let stored_geometry = FrameGeometry::native_logical(900.0, 700.0, 1.5);
    let summon = run_shell_frame_observing_clear(
        &mut shell,
        &ctx,
        stored_geometry,
        FrameEvents {
            keybind_pressed: true,
            cursor_monitor: Some(primary_cursor_monitor()),
            ..Default::default()
        },
    );
    assert_summon_commands(&summon.commands);
    assert!(summon.painted.texts > 0);
    assert!(shell.settings_open());
    assert_eq!(
        shell.keeper.keybind_registration(),
        KeybindRegistration::Failed
    );
    let texts = render_frame(&mut shell, &ctx, Vec::new());
    find_text(&texts, "Required");
}

#[test]
fn cancel_before_first_paint_with_failing_loader_still_summons_picker() {
    for trigger in [SplashCancelTrigger::Keybind, SplashCancelTrigger::TrayClick] {
        let (_dir, _store, mut shell) = saved_splash_shell(stored_splash_settings());
        let attempts = set_failing_logo(&mut shell);
        let ctx = frame_context();

        let cancel = run_shell_frame_observing_clear(
            &mut shell,
            &ctx,
            FrameGeometry::native_logical(350.0, 184.0, 1.0),
            trigger.events(),
        );

        assert_expiry_commands(&cancel.commands);
        assert_no_paint(&cancel.painted);
        assert_eq!(
            attempts.load(Ordering::SeqCst),
            0,
            "cancellation before the first paint must load no texture"
        );
        assert_eq!(
            shell.take_pending_visibility(),
            Some(VisibilityCommand::Hide)
        );
        assert_shadow_restore_consumed_once(&mut shell);
        assert_eq!(
            shell_phase(&shell),
            Phase::Waiting {
                summon_requested: true
            }
        );
    }
}

#[test]
fn splash_failure_does_not_prevent_settings_header_logo_loading() {
    let (_dir, _store, mut shell) = saved_splash_shell(stored_splash_settings());
    let splash_attempts = set_failing_logo(&mut shell);
    let (header_logo, header_requests) = recording_logo();
    shell.header_logo = header_logo;
    let ctx = frame_context();

    advance_failed_splash_to_hidden_picker(&mut shell, &ctx);
    assert_eq!(splash_attempts.load(Ordering::SeqCst), 1);
    assert!(
        header_requests.lock().unwrap().is_empty(),
        "the splash loaded the header Logo: {:?}",
        *header_requests.lock().unwrap()
    );

    shell.open_settings();
    let stored_geometry = FrameGeometry::native_logical(900.0, 700.0, 1.5);
    let frame =
        run_shell_frame_observing_clear(&mut shell, &ctx, stored_geometry, FrameEvents::default());
    assert!(frame.painted.texts > 0);
    assert!(!frame.painted.meshes.is_empty());
    assert_eq!(
        header_requests.lock().unwrap().len(),
        1,
        "settings did not load its own header Logo after the splash failed"
    );
    assert_eq!(
        splash_attempts.load(Ordering::SeqCst),
        1,
        "loading the header Logo touched the failed splash loader"
    );
}

fn assert_splash_cancel_handoff(trigger: SplashCancelTrigger, elapsed: Option<Duration>) {
    let (dir, store, mut shell) = saved_splash_shell(stored_splash_settings());
    let requests = install_recording_splash_loader(&mut shell);
    let settings_path = dir.path().join("settings.toml");
    let saved_file = std::fs::read_to_string(&settings_path).unwrap();
    let ctx = frame_context();
    let splash_geometry = FrameGeometry::native_logical(350.0, 184.0, 1.0);
    let handoff_geometry = FrameGeometry::native_logical(350.0, 184.0, 1.5);
    let stored_geometry = FrameGeometry::native_logical(900.0, 700.0, 1.5);

    shell
        .picker
        .capture(Capture::new("alpha", RecencyTime::new(ms(1))));
    shell
        .picker
        .capture(Capture::new("beta", RecencyTime::new(ms(2))));
    shell.picker.highlight_rank(1);
    assert_eq!(shell.picker.highlight(), Some(1));
    shell.open_settings();
    shell.start_capture();
    assert!(shell.settings_open());
    assert!(shell.capturing_keybind);

    if let Some(elapsed) = elapsed {
        let first = run_shell_frame_observing_clear(
            &mut shell,
            &ctx,
            splash_geometry,
            FrameEvents::default(),
        );
        assert!(first.commands.is_empty());
        assert_eq!(first.painted.meshes.len(), 1);
        assert!(first.clear_before_logic);
        assert_eq!(ctx.zoom_factor(), 1.0);
        assert_eq!(*requests.lock().unwrap(), vec![[350, 184]]);
        set_splash_started(&mut shell, Instant::now() - elapsed);
    } else {
        assert!(requests.lock().unwrap().is_empty());
    }

    let cancel =
        run_shell_frame_observing_clear(&mut shell, &ctx, splash_geometry, trigger.events());
    assert_expiry_commands(&cancel.commands);
    assert!(cancel.clear_before_logic);
    assert!(cancel.clear_after_logic);
    assert_no_paint(&cancel.painted);
    assert_eq!(
        shell.take_pending_visibility(),
        Some(VisibilityCommand::Hide)
    );
    assert_shadow_restore_consumed_once(&mut shell);
    assert_eq!(
        shell_phase(&shell),
        Phase::Waiting {
            summon_requested: true
        }
    );
    assert_ne!(shell_phase(&shell), Phase::Splash);
    assert!(shell.uses_transparent_clear());
    assert!(shell.is_hidden());
    assert_eq!(shell.splash_repaint_delay(), None);
    if elapsed.is_some() {
        assert_eq!(*requests.lock().unwrap(), vec![[350, 184]]);
    } else {
        assert!(requests.lock().unwrap().is_empty());
    }
    assert!(!shell.settings_open());
    assert!(!shell.capturing_keybind);
    assert_eq!(shell.picker.highlight(), Some(1));
    assert_eq!(ctx.zoom_factor(), 1.0);
    assert_eq!(std::fs::read_to_string(&settings_path).unwrap(), saved_file);

    let handoff =
        run_shell_frame_observing_clear(&mut shell, &ctx, handoff_geometry, FrameEvents::default());
    assert!(handoff.commands.is_empty());
    assert!(handoff.clear_before_logic);
    assert!(handoff.clear_after_logic);
    assert_no_paint(&handoff.painted);
    assert_eq!(ctx.zoom_factor(), 1.5);
    assert_eq!(
        shell_phase(&shell),
        Phase::Waiting {
            summon_requested: true
        }
    );
    assert!(shell.is_hidden());
    assert_eq!(shell.take_pending_visibility(), None);
    assert!(!shell.take_pending_shadow_restore());
    assert_eq!(shell.picker.highlight(), Some(1));
    assert_eq!(std::fs::read_to_string(&settings_path).unwrap(), saved_file);

    let land =
        run_shell_frame_observing_clear(&mut shell, &ctx, stored_geometry, FrameEvents::default());
    assert!(land.commands.is_empty());
    assert!(land.clear_before_logic);
    assert!(!land.clear_after_logic);
    assert_no_paint(&land.painted);
    assert_eq!(shell_phase(&shell), Phase::Landed { summon: true });
    assert!(!shell.uses_transparent_clear());
    assert!(shell.is_hidden());
    assert_eq!(shell.take_pending_visibility(), None);
    assert!(!shell.take_pending_shadow_restore());
    assert_eq!(shell.picker.highlight(), Some(1));
    assert_eq!(std::fs::read_to_string(&settings_path).unwrap(), saved_file);

    let summon = run_shell_frame_observing_clear(
        &mut shell,
        &ctx,
        stored_geometry,
        FrameEvents {
            cursor_monitor: Some(primary_cursor_monitor()),
            ..Default::default()
        },
    );
    assert!(!summon.clear_before_logic);
    assert!(!summon.clear_after_logic);
    assert_summon_commands(&summon.commands);
    assert!(summon.painted.texts > 0);
    assert_eq!(shell_phase(&shell), Phase::Picker);
    assert_eq!(
        shell.take_pending_visibility(),
        Some(VisibilityCommand::Summon)
    );
    assert!(!shell.take_pending_shadow_restore());
    assert!(!shell.is_hidden());
    assert!(!shell.uses_transparent_clear());
    assert_eq!(shell.picker.highlight(), Some(0));
    assert_eq!(shell.keyboard.focus(), Focus::Filter);
    assert_eq!(shell.splash_repaint_delay(), None);
    assert_eq!(std::fs::read_to_string(&settings_path).unwrap(), saved_file);
    assert_eq!(store.load().window_width, 900);
    assert_eq!(store.load().window_height, 700);
    assert_eq!(store.load().interface_scale_percent, 150);
}

#[test]
fn keybind_and_tray_click_cancel_splash_during_fade_in_hold_and_fade_out() {
    for trigger in [SplashCancelTrigger::Keybind, SplashCancelTrigger::TrayClick] {
        for elapsed in [ms(75), ms(600), ms(1925)] {
            assert_splash_cancel_handoff(trigger, Some(elapsed));
        }
    }
}

#[test]
fn cancel_before_first_paint_skips_splash_placement_and_loads_no_logo() {
    for trigger in [SplashCancelTrigger::Keybind, SplashCancelTrigger::TrayClick] {
        assert_splash_cancel_handoff(trigger, None);
    }
}

#[test]
fn cancel_takes_precedence_over_splash_expiry_on_the_same_pass() {
    for trigger in [SplashCancelTrigger::Keybind, SplashCancelTrigger::TrayClick] {
        let (_dir, _store, mut shell) = saved_splash_shell(stored_splash_settings());
        let ctx = frame_context();
        run_shell_frame(
            &mut shell,
            &ctx,
            FrameGeometry::native_logical(350.0, 184.0, 1.0),
            FrameEvents::default(),
        );
        set_splash_started(&mut shell, Instant::now() - ms(2000));

        let (commands, painted) = run_shell_frame(
            &mut shell,
            &ctx,
            FrameGeometry::native_logical(350.0, 184.0, 1.0),
            trigger.events(),
        );

        assert_expiry_commands(&commands);
        assert_no_paint(&painted);
        assert_eq!(
            shell_phase(&shell),
            Phase::Waiting {
                summon_requested: true
            }
        );
        assert_eq!(
            shell.take_pending_visibility(),
            Some(VisibilityCommand::Hide)
        );
    }
}

#[test]
fn keybind_and_tray_click_in_one_splash_frame_cancel_once() {
    let (_dir, _store, mut shell) = saved_splash_shell(stored_splash_settings());
    let ctx = frame_context();

    let (commands, painted) = run_shell_frame(
        &mut shell,
        &ctx,
        FrameGeometry::native_logical(350.0, 184.0, 1.0),
        FrameEvents {
            keybind_pressed: true,
            tray_clicked: true,
            ..Default::default()
        },
    );

    assert_expiry_commands(&commands);
    assert_no_paint(&painted);
    assert_eq!(
        shell_phase(&shell),
        Phase::Waiting {
            summon_requested: true
        }
    );
    assert_eq!(
        shell.take_pending_visibility(),
        Some(VisibilityCommand::Hide)
    );
}

#[test]
fn keybind_during_splash_is_cancellation_not_keybind_as_escape() {
    let (_dir, _store, mut shell) = saved_splash_shell(stored_splash_settings());
    let ctx = frame_context();
    run_shell_frame(
        &mut shell,
        &ctx,
        FrameGeometry::native_logical(350.0, 184.0, 1.0),
        FrameEvents::default(),
    );
    set_splash_started(&mut shell, Instant::now() - ms(600));
    shell.open_settings();
    shell.start_capture();

    let (commands, painted) = run_shell_frame(
        &mut shell,
        &ctx,
        FrameGeometry::native_logical(350.0, 184.0, 1.0),
        FrameEvents {
            keybind_pressed: true,
            focus_lost: true,
            ..Default::default()
        },
    );

    assert_expiry_commands(&commands);
    assert_no_paint(&painted);
    assert_eq!(
        shell_phase(&shell),
        Phase::Waiting {
            summon_requested: true
        }
    );
    assert_eq!(
        shell.take_pending_visibility(),
        Some(VisibilityCommand::Hide)
    );
    assert!(!shell.settings_open());
    assert!(!shell.capturing_keybind);
}

#[test]
fn cancellation_bounded_wait_gives_up_without_summoning_at_splash_geometry() {
    let (dir, store, mut shell) = saved_splash_shell(stored_splash_settings());
    let settings_path = dir.path().join("settings.toml");
    let saved_file = std::fs::read_to_string(&settings_path).unwrap();
    let ctx = frame_context();
    run_shell_frame(
        &mut shell,
        &ctx,
        FrameGeometry::native_logical(350.0, 184.0, 1.0),
        FrameEvents::default(),
    );
    set_splash_started(&mut shell, Instant::now() - ms(600));
    let (cancel_commands, cancel_painted) = run_shell_frame(
        &mut shell,
        &ctx,
        FrameGeometry::native_logical(350.0, 184.0, 1.0),
        FrameEvents {
            keybind_pressed: true,
            ..Default::default()
        },
    );
    assert_expiry_commands(&cancel_commands);
    assert_no_paint(&cancel_painted);
    assert_eq!(
        shell.take_pending_visibility(),
        Some(VisibilityCommand::Hide)
    );
    assert_eq!(
        shell_phase(&shell),
        Phase::Waiting {
            summon_requested: true
        }
    );

    let splash_geometry = FrameGeometry::native_logical(350.0, 184.0, 1.5);
    for frame in 0..59 {
        let (frame_commands, frame_painted) =
            run_shell_frame(&mut shell, &ctx, splash_geometry, FrameEvents::default());
        assert!(
            frame_commands.is_empty(),
            "frame {frame}: {frame_commands:?}"
        );
        assert_no_paint(&frame_painted);
        assert!(shell.uses_transparent_clear(), "frame {frame}");
        assert_eq!(
            shell_phase(&shell),
            Phase::Waiting {
                summon_requested: true
            },
            "frame {frame}"
        );
        assert!(shell.is_hidden());
        assert_eq!(shell.take_pending_visibility(), None);
        assert_eq!(std::fs::read_to_string(&settings_path).unwrap(), saved_file);
    }

    let (bound_commands, bound_painted) =
        run_shell_frame(&mut shell, &ctx, splash_geometry, FrameEvents::default());
    assert!(bound_commands.is_empty(), "{bound_commands:?}");
    assert_no_paint(&bound_painted);
    assert_eq!(shell_phase(&shell), Phase::Landed { summon: false });
    assert!(!shell.uses_transparent_clear());
    assert!(shell.is_hidden());
    assert_eq!(shell.take_pending_visibility(), None);
    assert_eq!(std::fs::read_to_string(&settings_path).unwrap(), saved_file);

    let (next_commands, _) =
        run_shell_frame(&mut shell, &ctx, splash_geometry, FrameEvents::default());
    assert!(next_commands.is_empty(), "{next_commands:?}");
    assert!(shell.is_hidden());
    assert_eq!(shell.take_pending_visibility(), None);
    assert_eq!(std::fs::read_to_string(&settings_path).unwrap(), saved_file);
    assert_eq!(shell.settings().window_width, 900);
    assert_eq!(shell.settings().window_height, 700);
    assert_eq!(store.load().window_width, 900);
    assert_eq!(store.load().window_height, 700);
}

fn advance_expired_splash_to_landed_reconciling(shell: &mut UiShell, ctx: &Context) {
    let splash_geometry = FrameGeometry::native_logical(350.0, 184.0, 1.0);
    let handoff_geometry = FrameGeometry::native_logical(350.0, 184.0, 1.5);
    let stored_geometry = FrameGeometry::native_logical(900.0, 700.0, 1.5);

    let (first_commands, first_painted) =
        run_shell_frame(shell, ctx, splash_geometry, FrameEvents::default());
    assert!(first_commands.is_empty());
    assert_eq!(first_painted.meshes.len(), 1);
    set_splash_started(shell, Instant::now() - ms(2000));

    let (expiry_commands, expiry_painted) =
        run_shell_frame(shell, ctx, splash_geometry, FrameEvents::default());
    assert_expiry_commands(&expiry_commands);
    assert_no_paint(&expiry_painted);
    assert_eq!(
        shell.take_pending_visibility(),
        Some(VisibilityCommand::Hide)
    );
    assert!(shell.is_hidden());
    assert_eq!(
        shell_phase(shell),
        Phase::Waiting {
            summon_requested: false
        }
    );
    assert!(!shell.settings_open());

    let (handoff_commands, handoff_painted) =
        run_shell_frame(shell, ctx, handoff_geometry, FrameEvents::default());
    assert!(handoff_commands.is_empty());
    assert_no_paint(&handoff_painted);
    assert_eq!(
        shell_phase(shell),
        Phase::Waiting {
            summon_requested: false
        }
    );
    assert!(!shell.settings_open());

    let (land_commands, land_painted) =
        run_shell_frame(shell, ctx, stored_geometry, FrameEvents::default());
    assert!(land_commands.is_empty());
    assert_no_paint(&land_painted);
    assert_eq!(shell_phase(shell), Phase::Landed { summon: false });
    assert!(shell.is_hidden());
    assert!(!shell.settings_open());
}

#[test]
fn natural_expiry_with_failed_keybind_stays_hidden_in_picker_with_settings_closed() {
    let (dir, store, mut shell) = saved_splash_shell(stored_splash_settings());
    let settings_path = dir.path().join("settings.toml");
    let saved_file = std::fs::read_to_string(&settings_path).unwrap();
    let ctx = frame_context();
    shell.report_keybind_registration(KeybindRegistration::Failed);
    assert_eq!(
        shell.keeper.keybind_registration(),
        KeybindRegistration::Failed
    );
    assert!(!shell.settings_open());

    advance_expired_splash_to_landed_reconciling(&mut shell, &ctx);

    let stored_geometry = FrameGeometry::native_logical(900.0, 700.0, 1.5);
    let (picker_commands, _) =
        run_shell_frame(&mut shell, &ctx, stored_geometry, FrameEvents::default());
    assert!(picker_commands.is_empty());
    assert_eq!(shell_phase(&shell), Phase::Picker);
    assert!(shell.is_hidden());
    assert!(!shell.settings_open());
    assert!(!shell.capturing_keybind);
    assert_eq!(shell.take_pending_visibility(), None);
    assert_eq!(
        shell.keeper.keybind_registration(),
        KeybindRegistration::Failed
    );
    assert_eq!(shell.settings().keybind, Keybind::default());
    assert_eq!(std::fs::read_to_string(&settings_path).unwrap(), saved_file);
    assert_eq!(store.load().window_width, 900);
    assert_eq!(store.load().window_height, 700);
    assert_eq!(store.load().interface_scale_percent, 150);
}

#[test]
fn summon_after_expired_splash_opens_failed_keybind_settings_once_for_keybind_and_tray() {
    for trigger in [SplashCancelTrigger::Keybind, SplashCancelTrigger::TrayClick] {
        let (_dir, store, mut shell) = saved_splash_shell(stored_splash_settings());
        let ctx = frame_context();
        shell.report_keybind_registration(KeybindRegistration::Failed);
        assert!(!shell.settings_open());
        advance_expired_splash_to_landed_reconciling(&mut shell, &ctx);
        let stored_geometry = FrameGeometry::native_logical(900.0, 700.0, 1.5);

        let mut events = trigger.events();
        events.cursor_monitor = Some(primary_cursor_monitor());
        let summon = run_shell_frame_observing_clear(&mut shell, &ctx, stored_geometry, events);
        assert!(!summon.clear_before_logic);
        assert!(!summon.clear_after_logic);
        assert_summon_commands(&summon.commands);
        assert!(summon.painted.texts > 0);
        assert_eq!(shell_phase(&shell), Phase::Picker);
        assert_eq!(
            shell.take_pending_visibility(),
            Some(VisibilityCommand::Summon)
        );
        assert!(!shell.is_hidden());
        assert!(!shell.uses_transparent_clear());
        assert!(shell.settings_open());
        assert!(!shell.capturing_keybind);
        assert_eq!(
            shell.keeper.keybind_registration(),
            KeybindRegistration::Failed
        );
        assert_eq!(shell.settings().keybind, Keybind::default());
        let texts = render_frame(&mut shell, &ctx, Vec::new());
        find_text(&texts, "Required");
        find_text(&texts, "Press a key combination…");
        assert!(shell.settings_open());
        assert_eq!(
            shell.keeper.keybind_registration(),
            KeybindRegistration::Failed
        );

        shell.close_settings();
        assert!(!shell.settings_open());
        let hide = run_shell_frame_observing_clear(
            &mut shell,
            &ctx,
            stored_geometry,
            FrameEvents {
                focus_lost: true,
                ..Default::default()
            },
        );
        assert_eq!(hide.commands, vec![ViewportCommand::Visible(false)]);
        assert_eq!(
            shell.take_pending_visibility(),
            Some(VisibilityCommand::Hide)
        );
        assert!(shell.is_hidden());
        assert!(!shell.settings_open());

        let mut events = trigger.events();
        events.cursor_monitor = Some(primary_cursor_monitor());
        let second = run_shell_frame_observing_clear(&mut shell, &ctx, stored_geometry, events);
        assert_summon_commands(&second.commands);
        assert!(second.painted.texts > 0);
        assert!(!shell.is_hidden());
        assert!(!shell.settings_open());
        assert_eq!(
            shell.take_pending_visibility(),
            Some(VisibilityCommand::Summon)
        );
        assert_eq!(
            shell.keeper.keybind_registration(),
            KeybindRegistration::Failed
        );
        assert_eq!(store.load().window_width, 900);
        assert_eq!(store.load().window_height, 700);
        assert_eq!(store.load().interface_scale_percent, 150);
    }
}

#[test]
fn cancelled_splash_with_failed_keybind_opens_settings_once_on_landed_summon() {
    for trigger in [SplashCancelTrigger::Keybind, SplashCancelTrigger::TrayClick] {
        let (dir, store, mut shell) = saved_splash_shell(stored_splash_settings());
        let settings_path = dir.path().join("settings.toml");
        let saved_file = std::fs::read_to_string(&settings_path).unwrap();
        let ctx = frame_context();
        let splash_geometry = FrameGeometry::native_logical(350.0, 184.0, 1.0);
        let handoff_geometry = FrameGeometry::native_logical(350.0, 184.0, 1.5);
        let stored_geometry = FrameGeometry::native_logical(900.0, 700.0, 1.5);

        shell.report_keybind_registration(KeybindRegistration::Failed);
        assert!(!shell.settings_open());
        assert!(!shell.capturing_keybind);
        let (first_commands, first_painted) =
            run_shell_frame(&mut shell, &ctx, splash_geometry, FrameEvents::default());
        assert!(first_commands.is_empty());
        assert_eq!(first_painted.meshes.len(), 1);
        assert!(!shell.settings_open());

        set_splash_started(&mut shell, Instant::now() - ms(600));
        let cancel =
            run_shell_frame_observing_clear(&mut shell, &ctx, splash_geometry, trigger.events());
        assert_expiry_commands(&cancel.commands);
        assert!(cancel.clear_before_logic);
        assert!(cancel.clear_after_logic);
        assert_no_paint(&cancel.painted);
        assert_eq!(
            shell.take_pending_visibility(),
            Some(VisibilityCommand::Hide)
        );
        assert_eq!(
            shell_phase(&shell),
            Phase::Waiting {
                summon_requested: true
            }
        );
        assert_ne!(shell_phase(&shell), Phase::Splash);
        assert!(shell.uses_transparent_clear());
        assert!(shell.is_hidden());
        assert!(!shell.settings_open());
        assert!(!shell.capturing_keybind);
        assert_eq!(
            shell.keeper.keybind_registration(),
            KeybindRegistration::Failed
        );
        assert_eq!(std::fs::read_to_string(&settings_path).unwrap(), saved_file);

        let handoff = run_shell_frame_observing_clear(
            &mut shell,
            &ctx,
            handoff_geometry,
            FrameEvents::default(),
        );
        assert!(handoff.commands.is_empty());
        assert!(handoff.clear_before_logic);
        assert!(handoff.clear_after_logic);
        assert_no_paint(&handoff.painted);
        assert_eq!(ctx.zoom_factor(), 1.5);
        assert_eq!(
            shell_phase(&shell),
            Phase::Waiting {
                summon_requested: true
            }
        );
        assert!(shell.is_hidden());
        assert_eq!(shell.take_pending_visibility(), None);
        assert!(!shell.settings_open());
        assert_eq!(std::fs::read_to_string(&settings_path).unwrap(), saved_file);

        let land = run_shell_frame_observing_clear(
            &mut shell,
            &ctx,
            stored_geometry,
            FrameEvents::default(),
        );
        assert!(land.commands.is_empty());
        assert!(land.clear_before_logic);
        assert!(!land.clear_after_logic);
        assert_no_paint(&land.painted);
        assert_eq!(shell_phase(&shell), Phase::Landed { summon: true });
        assert!(!shell.uses_transparent_clear());
        assert!(shell.is_hidden());
        assert_eq!(shell.take_pending_visibility(), None);
        assert!(!shell.settings_open());
        assert_eq!(std::fs::read_to_string(&settings_path).unwrap(), saved_file);

        let summon = run_shell_frame_observing_clear(
            &mut shell,
            &ctx,
            stored_geometry,
            FrameEvents {
                cursor_monitor: Some(primary_cursor_monitor()),
                ..Default::default()
            },
        );
        assert!(!summon.clear_before_logic);
        assert!(!summon.clear_after_logic);
        assert_summon_commands(&summon.commands);
        assert!(summon.painted.texts > 0);
        assert_eq!(shell_phase(&shell), Phase::Picker);
        assert_eq!(
            shell.take_pending_visibility(),
            Some(VisibilityCommand::Summon)
        );
        assert!(!shell.is_hidden());
        assert!(!shell.uses_transparent_clear());
        assert!(shell.settings_open());
        assert!(!shell.capturing_keybind);
        assert_eq!(
            shell.keeper.keybind_registration(),
            KeybindRegistration::Failed
        );
        let texts = render_frame(&mut shell, &ctx, Vec::new());
        find_text(&texts, "Required");
        find_text(&texts, "Press a key combination…");
        assert!(shell.settings_open());
        assert_eq!(
            shell.keeper.keybind_registration(),
            KeybindRegistration::Failed
        );
        assert_eq!(std::fs::read_to_string(&settings_path).unwrap(), saved_file);

        shell.close_settings();
        assert!(!shell.settings_open());
        let hide = run_shell_frame_observing_clear(
            &mut shell,
            &ctx,
            stored_geometry,
            FrameEvents {
                focus_lost: true,
                ..Default::default()
            },
        );
        assert_eq!(hide.commands, vec![ViewportCommand::Visible(false)]);
        assert_eq!(
            shell.take_pending_visibility(),
            Some(VisibilityCommand::Hide)
        );
        assert!(shell.is_hidden());
        assert!(!shell.settings_open());

        let mut events = trigger.events();
        events.cursor_monitor = Some(primary_cursor_monitor());
        let second = run_shell_frame_observing_clear(&mut shell, &ctx, stored_geometry, events);
        assert_summon_commands(&second.commands);
        assert!(second.painted.texts > 0);
        assert!(!shell.is_hidden());
        assert!(!shell.settings_open());
        assert_eq!(
            shell.take_pending_visibility(),
            Some(VisibilityCommand::Summon)
        );
        assert_eq!(
            shell.keeper.keybind_registration(),
            KeybindRegistration::Failed
        );
        assert_eq!(store.load().window_width, 900);
        assert_eq!(store.load().window_height, 700);
        assert_eq!(store.load().interface_scale_percent, 150);
    }
}

#[test]
fn registered_report_before_first_show_clears_pending_settings_open() {
    for report_registered_after_expiry in [false, true] {
        let (_dir, store, mut shell) = saved_splash_shell(stored_splash_settings());
        let ctx = frame_context();
        shell.report_keybind_registration(KeybindRegistration::Failed);
        assert!(!shell.settings_open());
        if !report_registered_after_expiry {
            shell.report_keybind_registration(KeybindRegistration::Registered);
            assert_eq!(
                shell.keeper.keybind_registration(),
                KeybindRegistration::Registered
            );
            assert!(!shell.settings_open());
        }

        advance_expired_splash_to_landed_reconciling(&mut shell, &ctx);

        if report_registered_after_expiry {
            shell.report_keybind_registration(KeybindRegistration::Registered);
            assert_eq!(
                shell.keeper.keybind_registration(),
                KeybindRegistration::Registered
            );
            assert!(shell.is_hidden());
            assert!(!shell.settings_open());
        }

        let stored_geometry = FrameGeometry::native_logical(900.0, 700.0, 1.5);
        let mut events = SplashCancelTrigger::Keybind.events();
        events.cursor_monitor = Some(primary_cursor_monitor());
        let summon = run_shell_frame_observing_clear(&mut shell, &ctx, stored_geometry, events);
        assert_summon_commands(&summon.commands);
        assert!(summon.painted.texts > 0);
        assert!(!shell.is_hidden());
        assert!(!shell.settings_open());
        assert!(!shell.capturing_keybind);
        assert_eq!(
            shell.take_pending_visibility(),
            Some(VisibilityCommand::Summon)
        );
        assert_eq!(
            shell.keeper.keybind_registration(),
            KeybindRegistration::Registered
        );
        assert_eq!(shell.settings().keybind, Keybind::default());
        let texts = render_frame(&mut shell, &ctx, Vec::new());
        assert!(texts.iter().all(|text| text.text != "Required"));
        assert_eq!(store.load().window_width, 900);
        assert_eq!(store.load().window_height, 700);
        assert_eq!(store.load().interface_scale_percent, 150);
    }
}

#[test]
fn failed_keybind_registration_during_splash_does_not_open_settings_or_take_input() {
    let mut shell = launch_shell();
    shell.query = "kept".to_owned();
    focus_gear_for_test(&mut shell);
    shell.report_keybind_registration(KeybindRegistration::Failed);

    assert_eq!(
        shell.keeper.keybind_registration(),
        KeybindRegistration::Failed
    );
    assert!(!shell.settings_open());
    assert!(!shell.capturing_keybind);

    let ctx = frame_context();
    let (commands, painted) = run_shell_frame(
        &mut shell,
        &ctx,
        FrameGeometry::splash(1.0),
        FrameEvents::default(),
    );

    assert!(commands.is_empty());
    assert_eq!(painted.texts, 0);
    assert_eq!(painted.rects, 0);
    assert_eq!(painted.others, 0);
    assert_eq!(painted.meshes.len(), 1);
    assert_eq!(shell_phase(&shell), Phase::Splash);
    assert!(shell.is_hidden());
    assert_eq!(shell.splash_repaint_delay(), Some(ms(16)));
    assert!(!shell.settings_open());
    assert!(!shell.capturing_keybind);
    assert_eq!(shell.take_pending_visibility(), None);

    set_splash_started(&mut shell, Instant::now() - ms(600));
    let (hold_commands, hold_painted) = run_shell_frame(
        &mut shell,
        &ctx,
        FrameGeometry::splash(1.0),
        FrameEvents::default(),
    );
    assert!(hold_commands.is_empty());
    assert_eq!(hold_painted.meshes.len(), 1);
    assert!(
        hold_painted.meshes[0]
            .vertex_colors
            .iter()
            .all(|color| color.a() == 255)
    );
    assert_eq!(hold_painted.texts, 0);
    assert!(!shell.settings_open());
    assert!(!shell.capturing_keybind);

    let input_ctx = Context::default();
    input_ctx.input_mut(|input| input.events.push(Event::Text("typed".to_owned())));
    push_key(&input_ctx, eframe::egui::Key::Escape);
    push_key(&input_ctx, eframe::egui::Key::Enter);
    input_ctx.input_mut(|input| input.events.extend(click_at(pos2(40.0, 40.0))));
    shell.logic(
        &input_ctx,
        FrameEvents {
            focus_lost: true,
            workspace_changed: true,
            window_exposed: true,
            window_concealed: true,
            ..Default::default()
        },
    );

    assert!(viewport_commands(&input_ctx).is_empty());
    assert_eq!(shell.take_pending_visibility(), None);
    assert_eq!(shell_phase(&shell), Phase::Splash);
    assert!(shell.is_hidden());
    assert_eq!(shell.query, "kept");
    assert_eq!(shell.keyboard.focus(), Focus::Gear);
    assert!(!shell.settings_open());
    assert!(!shell.capturing_keybind);
    assert_eq!(
        shell.keeper.keybind_registration(),
        KeybindRegistration::Failed
    );
}

#[test]
fn landing_summons_once_even_with_visibility_events_on_that_frame() {
    let (_dir, _store, mut shell) = saved_splash_shell(stored_splash_settings());
    let ctx = frame_context();
    let splash_geometry = FrameGeometry::native_logical(350.0, 184.0, 1.0);
    let stored_geometry = FrameGeometry::native_logical(900.0, 700.0, 1.5);
    run_shell_frame(&mut shell, &ctx, splash_geometry, FrameEvents::default());
    set_splash_started(&mut shell, Instant::now() - ms(600));
    run_shell_frame(
        &mut shell,
        &ctx,
        splash_geometry,
        FrameEvents {
            keybind_pressed: true,
            ..Default::default()
        },
    );
    run_shell_frame(&mut shell, &ctx, stored_geometry, FrameEvents::default());
    assert_eq!(shell_phase(&shell), Phase::Landed { summon: true });

    let summon = run_shell_frame_observing_clear(
        &mut shell,
        &ctx,
        stored_geometry,
        FrameEvents {
            keybind_pressed: true,
            tray_clicked: true,
            focus_lost: true,
            workspace_changed: true,
            cursor_monitor: Some(primary_cursor_monitor()),
            ..Default::default()
        },
    );

    assert!(!summon.clear_before_logic);
    assert_summon_commands(&summon.commands);
    assert!(summon.painted.texts > 0);
    assert_eq!(
        shell.take_pending_visibility(),
        Some(VisibilityCommand::Summon)
    );
    assert!(!shell.is_hidden());
    assert!(!shell.uses_transparent_clear());
    assert_eq!(shell_phase(&shell), Phase::Picker);
}

#[test]
fn transition_frames_paint_nothing_until_the_summon_frame_paints_picker() {
    let (_dir, _store, mut shell) = saved_splash_shell(stored_splash_settings());
    let ctx = frame_context();
    let splash_geometry = FrameGeometry::native_logical(350.0, 184.0, 1.0);
    let handoff_geometry = FrameGeometry::native_logical(350.0, 184.0, 1.5);
    let stored_geometry = FrameGeometry::native_logical(900.0, 700.0, 1.5);
    run_shell_frame(&mut shell, &ctx, splash_geometry, FrameEvents::default());
    set_splash_started(&mut shell, Instant::now() - ms(600));

    let cancel = run_shell_frame_observing_clear(
        &mut shell,
        &ctx,
        splash_geometry,
        FrameEvents {
            keybind_pressed: true,
            ..Default::default()
        },
    );
    assert!(cancel.clear_before_logic);
    assert_no_paint(&cancel.painted);

    let handoff =
        run_shell_frame_observing_clear(&mut shell, &ctx, handoff_geometry, FrameEvents::default());
    assert!(handoff.clear_before_logic);
    assert_no_paint(&handoff.painted);

    let land =
        run_shell_frame_observing_clear(&mut shell, &ctx, stored_geometry, FrameEvents::default());
    assert!(land.clear_before_logic);
    assert_no_paint(&land.painted);

    let summon = run_shell_frame_observing_clear(
        &mut shell,
        &ctx,
        stored_geometry,
        FrameEvents {
            cursor_monitor: Some(primary_cursor_monitor()),
            ..Default::default()
        },
    );
    assert!(!summon.clear_before_logic);
    assert!(summon.painted.texts > 0);
    assert!(summon.painted.rects > 0);
}
