//! Composition root: load policy from the core, wire both adapters, run the UI.

#![cfg_attr(
    not(any(test, debug_assertions, feature = "dev-console")),
    windows_subsystem = "windows"
)]

use std::fs::{self, OpenOptions};
use std::path::Path;
use std::sync::Arc;
#[cfg(any(target_os = "windows", test))]
use std::time::Duration;

use eframe::egui;
use rappel_core::{
    CapturedContent, NativeShell, RestoreOutcome, SettingsKeeper, SettingsStore, SizeBudget,
    WakeSignal,
};
#[cfg(target_os = "linux")]
use rappel_core::{WINDOW_HEIGHT_RANGE, WINDOW_WIDTH_RANGE};
use rappel_ui_shell::{FrameEvents, UiShell, VisibilityCommand};
#[cfg(target_os = "windows")]
use raw_window_handle::HasWindowHandle;
#[cfg(any(target_os = "windows", test))]
use raw_window_handle::RawWindowHandle;
#[cfg(target_os = "windows")]
use winit::platform::windows::WindowExtWindows as _;

#[cfg(target_os = "windows")]
mod tray;

mod paths;

#[cfg(test)]
mod fake_shell;

#[cfg(target_os = "linux")]
type PlatformShell = rappel_linux_shell::LinuxShell;
#[cfg(target_os = "windows")]
type PlatformShell = rappel_windows_shell::WindowsShell;

#[cfg(any(target_os = "windows", test))]
const SPLASH_SIZE: [f32; 2] = rappel_ui_shell::Logo::logical_size();

/// The window is frameless on every platform: no OS title bar, move or resize.
/// The taskbar flag applies at window creation only; a later change recreates
/// the window.
fn base_viewport() -> egui::ViewportBuilder {
    egui::ViewportBuilder::default()
        .with_title("Rappel")
        .with_decorations(false)
        .with_taskbar(false)
}

/// The Windows root starts as the transparent, non-activating splash viewport
/// and is reconfigured in place once hidden, never recreated.
#[cfg(any(target_os = "windows", test))]
fn splash_viewport() -> egui::ViewportBuilder {
    base_viewport()
        .with_transparent(true)
        .with_inner_size(SPLASH_SIZE)
        .with_active(false)
        .with_window_level(egui::WindowLevel::AlwaysOnTop)
}

#[cfg(any(target_os = "windows", test))]
fn win32_hwnd(handle: RawWindowHandle) -> Option<isize> {
    match handle {
        RawWindowHandle::Win32(handle) => Some(handle.hwnd.get()),
        _ => None,
    }
}

/// Sets up the splash root once the OS window exists: drop the undecorated
/// shadow, re-apply the DWM per-pixel alpha opt-in, and cloak the window from
/// composition until the first presented frame and placement are ready.
#[cfg(any(target_os = "windows", test))]
fn configure_splash_window(
    handle: Result<RawWindowHandle, raw_window_handle::HandleError>,
    disable_undecorated_shadow: impl FnOnce(),
    enable_transparent_background: impl FnOnce(isize) -> Result<(), i32>,
    cloak_for_first_frame: impl FnOnce(isize) -> Result<(), i32>,
) -> Option<isize> {
    disable_undecorated_shadow();
    let hwnd = handle.ok().and_then(win32_hwnd)?;
    if let Err(code) = enable_transparent_background(hwnd) {
        tracing::error!(
            "could not enable transparent window background: HRESULT 0x{:08X}",
            code as u32
        );
    }
    match cloak_for_first_frame(hwnd) {
        Ok(()) => Some(hwnd),
        Err(code) => {
            tracing::error!(
                "could not cloak splash window: HRESULT 0x{:08X}",
                code as u32
            );
            None
        }
    }
}

#[cfg(any(target_os = "windows", test))]
fn restore_picker_shadow_once<W>(
    requested: bool,
    window: Option<&W>,
    enable_undecorated_shadow: impl FnOnce(&W),
) {
    if !requested {
        return;
    }
    let Some(window) = window else {
        tracing::error!("could not restore picker window shadow: root window unavailable");
        return;
    };
    enable_undecorated_shadow(window);
}

#[cfg(any(target_os = "windows", test))]
const SPLASH_REVEAL_FALLBACK_PASSES: u8 = 6;

#[cfg(any(target_os = "windows", test))]
const SPLASH_PLACEMENT_TOLERANCE_POINTS: f32 = 1.0;

/// The splash root's cloak until its first frame is presented and its
/// placement has landed.
#[cfg(any(target_os = "windows", test))]
#[derive(Debug)]
struct CloakedSplash {
    hwnd: isize,
    logic_passes: u8,
}

#[cfg(any(target_os = "windows", test))]
impl CloakedSplash {
    fn new(hwnd: isize) -> Self {
        Self {
            hwnd,
            logic_passes: 0,
        }
    }

    /// Advances one logic pass. Returns the handle to reveal once the first
    /// frame has been painted and the requested placement has landed, when no
    /// placement remains to wait for, or after the fallback wait.
    fn poll(
        &mut self,
        target: Option<egui::Pos2>,
        outer_rect: Option<egui::Rect>,
    ) -> Option<isize> {
        self.logic_passes = self.logic_passes.saturating_add(1);
        if splash_should_reveal(self.logic_passes, target, outer_rect) {
            Some(self.hwnd)
        } else {
            None
        }
    }
}

#[cfg(any(target_os = "windows", test))]
fn splash_should_reveal(
    logic_passes: u8,
    target: Option<egui::Pos2>,
    outer_rect: Option<egui::Rect>,
) -> bool {
    if logic_passes <= 1 {
        return false;
    }
    let Some(target) = target else {
        return true;
    };
    let landed = outer_rect.is_some_and(|rect| placement_landed(rect.min, target));
    landed || logic_passes >= SPLASH_REVEAL_FALLBACK_PASSES
}

#[cfg(any(target_os = "windows", test))]
fn placement_landed(observed: egui::Pos2, target: egui::Pos2) -> bool {
    (observed.x - target.x).abs() <= SPLASH_PLACEMENT_TOLERANCE_POINTS
        && (observed.y - target.y).abs() <= SPLASH_PLACEMENT_TOLERANCE_POINTS
}

#[cfg(any(target_os = "windows", test))]
const TRANSPARENT_CLEAR_COLOR: [f32; 4] = [0.0, 0.0, 0.0, 0.0];

/// The opaque picker clear: the panel fill's RGB with full alpha.
#[cfg(any(target_os = "windows", test))]
fn picker_clear_color(visuals: &egui::Visuals) -> [f32; 4] {
    let [red, green, blue, _alpha] = visuals.panel_fill.to_normalized_gamma_f32();
    [red, green, blue, 1.0]
}

#[cfg(any(target_os = "windows", test))]
const HIDDEN_REPAINT_INTERVAL: Duration = Duration::from_millis(100);

#[cfg(any(target_os = "windows", test))]
#[derive(Clone, Copy)]
enum WindowExposure {
    Shown,
    Hidden,
}

/// The next Windows frame delay: an active splash timeline wins; otherwise a
/// hidden window keeps polling at the throttled rate so the global keybind is
/// still polled.
#[cfg(any(target_os = "windows", test))]
fn repaint_delay(splash: Option<Duration>, exposure: WindowExposure) -> Option<Duration> {
    splash.or(match exposure {
        WindowExposure::Hidden => Some(HIDDEN_REPAINT_INTERVAL),
        WindowExposure::Shown => None,
    })
}

/// The OS window-deactivation edge, read from this frame's events rather than
/// from a focused level flag.
fn focus_lost(events: &[egui::Event]) -> bool {
    events
        .iter()
        .any(|event| matches!(event, egui::Event::WindowFocused(false)))
}

struct App<S: NativeShell> {
    shell: UiShell,
    native: S,
    /// The Size budget the native shell last received, so an unchanged
    /// settings value never reaches it again.
    applied_size_budget: SizeBudget,
    /// Outcomes produced by a write that failed to queue, waiting to enter the
    /// UI as frame input on the next logic pass.
    queued_restore_outcomes: Vec<RestoreOutcome>,
    // The icon is presence-only: dropping the adapter removes it on exit.
    #[cfg(target_os = "windows")]
    tray: Option<tray::TrayAdapter>,
    #[cfg(target_os = "windows")]
    cloaked_splash: Option<CloakedSplash>,
    #[cfg(target_os = "windows")]
    root_window: Option<Arc<winit::window::Window>>,
}

impl<S: NativeShell> App<S> {
    fn new(shell: UiShell, native: S) -> App<S> {
        App {
            applied_size_budget: shell.settings().size_budget,
            shell,
            native,
            queued_restore_outcomes: Vec::new(),
            #[cfg(target_os = "windows")]
            tray: None,
            #[cfg(target_os = "windows")]
            cloaked_splash: None,
            #[cfg(target_os = "windows")]
            root_window: None,
        }
    }

    fn flush_writes(&mut self, ctx: &egui::Context) {
        while let Some(content) = self.shell.take_pending_write() {
            if let Err(error) = self.native.write(content) {
                tracing::error!("clipboard write failed: {error}");
                self.queued_restore_outcomes.push(RestoreOutcome::Rejected);
                // Flush runs after the frame's logic, so ask for another
                // frame to deliver the rejection to the pending selection.
                ctx.request_repaint();
            }
        }
    }

    /// Collects every Restore outcome waiting for the UI — immediate queue
    /// failures recorded by an earlier flush and asynchronous reports from
    /// the native shell.
    fn take_restore_outcomes(&mut self) -> Vec<RestoreOutcome> {
        let mut outcomes = std::mem::take(&mut self.queued_restore_outcomes);
        while let Some(outcome) = self.native.try_take_restore_outcome() {
            outcomes.push(outcome);
        }
        outcomes
    }

    /// A reported registration repaints, so a result landing after `ui`
    /// shows without further input.
    fn flush_keybind_changes(&mut self, ctx: &egui::Context) {
        while let Some(change) = self.shell.take_keybind_change() {
            self.native.rebind_keybind(&change);
            ctx.request_repaint();
        }
    }

    /// Hands the visibility the executed steps left to the shell.
    fn flush_visibility(&mut self) {
        while let Some(command) = self.shell.take_pending_visibility() {
            match command {
                VisibilityCommand::Summon => self.native.summon(),
                VisibilityCommand::Hide => self.native.hide(),
            }
        }
    }

    /// Hands a changed Size budget to the native shell; a changed budget
    /// applies to the next capture, never to one already taken. The Linux
    /// shell accepts it as a documented no-op.
    fn flush_size_budget(&mut self) {
        let budget = self.shell.settings().size_budget;
        if budget == self.applied_size_budget {
            return;
        }
        self.native.set_size_budget(budget);
        self.applied_size_budget = budget;
    }

    /// Drains queued keybind registration outcomes and reports each to the
    /// shell, requesting a repaint so a result landing after `ui` shows
    /// without further input.
    fn flush_keybind_reports(&mut self, ctx: &egui::Context) {
        while let Some(registration) = self.native.try_take_keybind_registration() {
            self.shell.report_keybind_registration(registration);
            ctx.request_repaint();
        }
    }

    /// Hands shell-staged commands to the adapters. Called after both `logic`
    /// and `ui` so a selection made on the frame the window hides still writes.
    fn flush_shell_commands(&mut self, ctx: &egui::Context) {
        self.flush_writes(ctx);
        self.flush_keybind_changes(ctx);
        self.flush_keybind_reports(ctx);
        self.flush_visibility();
        self.flush_size_budget();
    }

    #[cfg(target_os = "windows")]
    fn restore_picker_shadow(&mut self) {
        let requested = self.shell.take_pending_shadow_restore();
        restore_picker_shadow_once(requested, self.root_window.as_deref(), |window| {
            window.set_undecorated_shadow(true)
        });
    }

    #[cfg(target_os = "windows")]
    fn reveal_cloaked_splash(&mut self, ctx: &egui::Context) {
        let Some(splash) = self.cloaked_splash.as_mut() else {
            return;
        };
        let target = self.shell.splash_placement_target();
        let outer_rect = ctx.input(|input| input.viewport().outer_rect);
        let Some(hwnd) = splash.poll(target, outer_rect) else {
            return;
        };
        if let Err(code) = rappel_windows_shell::uncloak_window(hwnd) {
            tracing::error!(
                "could not reveal splash window: HRESULT 0x{:08X}",
                code as u32
            );
        }
        self.cloaked_splash = None;
    }

    /// Schedules the next Windows frame: the splash timeline drives its fades
    /// and deadline, and a hidden window keeps polling so the global keybind is
    /// still checked.
    #[cfg(target_os = "windows")]
    fn schedule_repaint(&self, ctx: &egui::Context) {
        let exposure = if self.shell.is_hidden() {
            WindowExposure::Hidden
        } else {
            WindowExposure::Shown
        };
        if let Some(delay) = repaint_delay(self.shell.splash_repaint_delay(), exposure) {
            ctx.request_repaint_after(delay);
        }
    }

    fn frame_logic(&mut self, ctx: &egui::Context) {
        #[cfg(target_os = "windows")]
        self.restore_picker_shadow();
        let restore_outcomes = self.take_restore_outcomes();
        // Both shells hand over the whole capture they observed.
        let mut captures: Vec<CapturedContent> = Vec::new();
        while let Some(content) = self.native.try_take_capture() {
            captures.push(content);
        }
        // The focus event is real egui input on every platform; the adapter
        // judges the edge and may defer it for verification before reporting a
        // genuine loss.
        let edge = ctx.input(|input| focus_lost(&input.events));
        let focus_lost = self.native.take_focus_lost(edge);
        self.shell.logic(
            ctx,
            FrameEvents {
                restore_outcomes,
                captures,
                keybind_pressed: self.native.try_take_keybind(),
                cursor_monitor: self.native.cursor_monitor(),
                focus_lost,
                // A native shell with a workspace watcher raises this on
                // workspace change events; others leave it at its false
                // default.
                workspace_changed: self.native.try_take_workspace_change(),
                // The exposure and concealment edges are raised when the
                // hidden window is shown on or taken off the compositor, and
                // stay false where the platform has no such edges.
                window_exposed: self.native.try_take_window_exposed(),
                window_concealed: self.native.try_take_window_concealed(),
                // The tray edges are raised only on Windows.
                #[cfg(target_os = "windows")]
                tray_clicked: self
                    .tray
                    .as_ref()
                    .is_some_and(tray::TrayAdapter::try_take_click),
                #[cfg(not(target_os = "windows"))]
                tray_clicked: false,
                #[cfg(target_os = "windows")]
                quit_requested: self
                    .tray
                    .as_ref()
                    .is_some_and(tray::TrayAdapter::try_take_quit),
                #[cfg(not(target_os = "windows"))]
                quit_requested: false,
            },
        );
        #[cfg(target_os = "windows")]
        self.reveal_cloaked_splash(ctx);
        #[cfg(target_os = "windows")]
        self.schedule_repaint(ctx);
        self.flush_shell_commands(ctx);
    }

    fn frame_ui(&mut self, ui: &mut egui::Ui) {
        self.shell.ui(ui);
        #[cfg(target_os = "windows")]
        self.schedule_repaint(ui.ctx());
        self.flush_shell_commands(ui.ctx());
    }

    fn exit(&mut self) {
        self.native.shutdown();
    }
}

impl<S: NativeShell> eframe::App for App<S> {
    #[cfg(target_os = "windows")]
    fn clear_color(&self, visuals: &egui::Visuals) -> [f32; 4] {
        if self.shell.uses_transparent_clear() {
            TRANSPARENT_CLEAR_COLOR
        } else {
            picker_clear_color(visuals)
        }
    }

    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.frame_logic(ctx);
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        self.frame_ui(ui);
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        self.exit();
    }
}

/// Creates and clears the diagnostics file, then builds the ERROR-only
/// subscriber that writes it.
///
/// `tracing-appender` 0.2.5 opens with append+create and cannot truncate, so
/// the file is cleared here before the rolling writer opens it. Returns `None`
/// when the path has no parent or file name, or when the file cannot be
/// created or truncated.
fn open_diagnostics_subscriber(path: &Path) -> Option<impl tracing::Subscriber + use<>> {
    let root = path.parent()?;
    let file_name = path.file_name()?;
    fs::create_dir_all(root).ok()?;
    OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .open(path)
        .ok()?;
    let writer = tracing_appender::rolling::never(root, file_name);
    Some(
        tracing_subscriber::fmt()
            .with_max_level(tracing::Level::ERROR)
            .with_ansi(false)
            .with_writer(writer)
            .finish(),
    )
}

/// There is no single-instance guard: a second launch truncates the file held
/// open by the first process, and both append to it.
fn install_diagnostics(path: &Path) {
    let Some(subscriber) = open_diagnostics_subscriber(path) else {
        return;
    };
    // Startup installs the only global subscriber; leave a pre-existing one
    // (for example a test harness's) untouched.
    let _ = tracing::subscriber::set_global_default(subscriber);
}

/// Panic details go through the active subscriber so a console-detached build
/// still records them; with no subscriber the event is dropped.
fn report_panic(info: &std::panic::PanicHookInfo<'_>) {
    let payload = info.payload();
    // `dyn Any` has no Display impl, so only the string payloads produced by
    // `panic!` can be rendered as the message.
    let message = payload
        .downcast_ref::<&str>()
        .copied()
        .or_else(|| payload.downcast_ref::<String>().map(String::as_str))
        .unwrap_or("panic with a non-string payload");
    let location = info.location();
    let file = location.map_or("unknown", |location| location.file());
    let line = location.map_or(0, |location| location.line());
    let column = location.map_or(0, |location| location.column());

    tracing::error!(
        panic.file = file,
        panic.line = line,
        panic.column = column,
        backtrace = %std::backtrace::Backtrace::force_capture(),
        "{message}"
    );
}

/// Global and installed once at startup: `set_hook` panics on a panicking
/// thread, and panics before `main()` runs cannot be captured.
fn install_panic_hook() {
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        report_panic(info);
        previous(info);
    }));
}

fn build_app<S: NativeShell>(mut native: S, keeper: SettingsKeeper, ctx: &egui::Context) -> App<S> {
    let wake_ctx = ctx.clone();
    let wake: WakeSignal = Arc::new(move || wake_ctx.request_repaint());
    let size_budget = keeper.values().size_budget;
    if let Err(error) = native.start(wake, size_budget) {
        tracing::error!("clipboard monitor did not start: {error}");
    }
    native.start_keybind(&keeper.values().keybind);
    let shell = UiShell::new(keeper);
    #[cfg(target_os = "linux")]
    shell.apply_interface_scale(ctx);
    #[cfg(target_os = "windows")]
    let shell = {
        let mut shell = shell;
        shell.begin_splash_launch();
        shell
    };
    App::new(shell, native)
}

fn main() -> eframe::Result {
    // Resolved once at startup: the settings store and the diagnostics file
    // are built from the same pair. When the user directories cannot be
    // resolved, the app runs with shipped defaults and no diagnostics file.
    let paths = paths::from_user_directories();
    if let Some(paths) = &paths {
        install_diagnostics(paths.diagnostics());
    }
    install_panic_hook();
    let store = paths
        .as_ref()
        .map(|paths| SettingsStore::at(paths.settings()));
    let keeper = SettingsKeeper::load(store);

    #[cfg(target_os = "linux")]
    let viewport = {
        let settings = keeper.values();
        // Eframe creates the window while zoom_factor is still 1.0 and the
        // saved Interface Scale is applied before the first rendered pass, so
        // these stored values are already native logical pixels at creation.
        base_viewport()
            .with_inner_size([settings.window_width as f32, settings.window_height as f32])
            .with_min_inner_size([
                *WINDOW_WIDTH_RANGE.start() as f32,
                *WINDOW_HEIGHT_RANGE.start() as f32,
            ])
    };
    #[cfg(target_os = "windows")]
    let viewport = splash_viewport();
    let options = eframe::NativeOptions {
        viewport,
        renderer: eframe::Renderer::Glow,
        persist_window: false,
        ..Default::default()
    };

    eframe::run_native(
        "Rappel",
        options,
        Box::new(move |cc| {
            #[cfg(target_os = "windows")]
            let (cloaked_hwnd, root_window) = {
                let window = cc.winit_window();
                let root_window = window.cloned();
                let cloaked_hwnd = configure_splash_window(
                    cc.window_handle().map(|handle| handle.as_raw()),
                    || {
                        if let Some(window) = window {
                            window.set_undecorated_shadow(false);
                        }
                    },
                    rappel_windows_shell::enable_transparent_background,
                    rappel_windows_shell::cloak_window,
                );
                (cloaked_hwnd, root_window)
            };
            rappel_ui_shell::install_fonts(&cc.egui_ctx);
            rappel_ui_shell::install_style(&cc.egui_ctx);
            rappel_ui_shell::install_input_options(&cc.egui_ctx);

            let app = build_app(PlatformShell::new(), keeper, &cc.egui_ctx);

            #[cfg(target_os = "windows")]
            let app = {
                let mut app = app;
                app.tray = match tray::TrayAdapter::start() {
                    Ok(adapter) => Some(adapter),
                    Err(error) => {
                        tracing::error!("tray icon did not start: {error}");
                        None
                    }
                };
                app.cloaked_splash = cloaked_hwnd.map(CloakedSplash::new);
                app.root_window = root_window;
                app
            };

            Ok(Box::new(app))
        }),
    )
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::{Path, PathBuf};
    use std::sync::atomic::{AtomicU32, AtomicUsize, Ordering};
    use std::sync::{Arc, Mutex, MutexGuard};
    use std::time::Duration;

    use eframe::egui::{Event, WindowLevel, pos2, vec2};
    use raw_window_handle::{AppKitWindowHandle, HandleError, RawWindowHandle, Win32WindowHandle};

    use super::paths::DIAGNOSTICS_FILE;
    use super::{
        CloakedSplash, SPLASH_REVEAL_FALLBACK_PASSES, TRANSPARENT_CLEAR_COLOR, WindowExposure,
        configure_splash_window, focus_lost, install_panic_hook, open_diagnostics_subscriber,
        picker_clear_color, placement_landed, repaint_delay, restore_picker_shadow_once,
        splash_viewport,
    };

    #[test]
    fn windows_splash_viewport_is_transparent_frameless_and_non_activating_at_splash_size() {
        let viewport = splash_viewport();

        assert_eq!(viewport.title.as_deref(), Some("Rappel"));
        assert_eq!(viewport.decorations, Some(false));
        assert_eq!(viewport.taskbar, Some(false));
        assert_eq!(viewport.transparent, Some(true));
        assert_eq!(viewport.inner_size, Some(vec2(350.0, 184.0)));
        assert_eq!(viewport.active, Some(false));
        assert_eq!(viewport.window_level, Some(WindowLevel::AlwaysOnTop));
        assert_eq!(viewport.min_inner_size, None);
        assert_eq!(viewport.mouse_passthrough, None);
    }

    #[test]
    fn splash_window_setup_disables_shadow_then_opts_in_transparency_then_cloaks() {
        use std::cell::RefCell;
        use std::num::NonZeroIsize;

        let hwnd = NonZeroIsize::new(0x1234).expect("non-zero handle");
        let events = RefCell::new(Vec::new());

        let cloaked = configure_splash_window(
            Ok(RawWindowHandle::Win32(Win32WindowHandle::new(hwnd))),
            || events.borrow_mut().push("shadow"),
            |received| {
                events.borrow_mut().push(if received == hwnd.get() {
                    "transparency"
                } else {
                    "unexpected handle"
                });
                Ok(())
            },
            |received| {
                events.borrow_mut().push(if received == hwnd.get() {
                    "cloak"
                } else {
                    "unexpected handle"
                });
                Ok(())
            },
        );

        assert_eq!(*events.borrow(), ["shadow", "transparency", "cloak"]);
        assert_eq!(cloaked, Some(hwnd.get()));
    }

    #[test]
    fn splash_window_setup_returns_no_handle_when_cloaking_fails() {
        use std::num::NonZeroIsize;

        let hwnd = NonZeroIsize::new(0x1234).expect("non-zero handle");
        let cloaked = configure_splash_window(
            Ok(RawWindowHandle::Win32(Win32WindowHandle::new(hwnd))),
            || {},
            |_| Ok(()),
            |_| Err(-1),
        );

        assert_eq!(cloaked, None);
    }

    #[test]
    fn splash_window_setup_skips_dwm_without_a_win32_handle() {
        use std::cell::Cell;
        use std::ptr::NonNull;

        for handle in [
            Ok(RawWindowHandle::AppKit(AppKitWindowHandle::new(
                NonNull::dangling(),
            ))),
            Err(HandleError::NotSupported),
        ] {
            let shadow_disabled = Cell::new(false);
            let transparency_called = Cell::new(false);
            let cloak_called = Cell::new(false);

            let cloaked = configure_splash_window(
                handle,
                || shadow_disabled.set(true),
                |_| {
                    transparency_called.set(true);
                    Ok(())
                },
                |_| {
                    cloak_called.set(true);
                    Ok(())
                },
            );

            assert!(shadow_disabled.get());
            assert!(!transparency_called.get());
            assert!(!cloak_called.get());
            assert_eq!(cloaked, None);
        }
    }

    #[test]
    fn picker_shadow_restore_is_skipped_when_not_requested() {
        let mut toggles = 0;

        restore_picker_shadow_once(false, Some(&()), |_| toggles += 1);

        assert_eq!(toggles, 0);
    }

    #[test]
    fn picker_shadow_restore_enables_shadow_once_when_requested_with_a_window() {
        let mut toggles = 0;

        restore_picker_shadow_once(true, Some(&()), |_| toggles += 1);

        assert_eq!(toggles, 1);
    }

    #[test]
    fn picker_shadow_restore_without_a_window_logs_one_error_and_continues() {
        let dir = TempDir::new("shadow-restore-missing-window");
        let (file, subscriber) = diagnostics_writer(&dir);
        let mut toggles = 0;

        tracing::subscriber::with_default(subscriber, || {
            restore_picker_shadow_once::<()>(true, None, |_| toggles += 1);
        });

        assert_eq!(toggles, 0);
        let text = fs::read_to_string(&file).unwrap();
        let errors: Vec<_> = text.lines().filter(|line| line.contains("ERROR")).collect();
        assert_eq!(errors.len(), 1, "{text}");
        assert!(
            errors[0].contains("could not restore picker window shadow: root window unavailable"),
            "{text}"
        );
    }

    #[test]
    fn cloaked_splash_waits_through_the_first_logic_pass() {
        let mut splash = CloakedSplash::new(0x1234);

        assert_eq!(splash.poll(None, None), None);
    }

    #[test]
    fn cloaked_splash_reveals_on_the_next_pass_without_a_pending_placement() {
        let mut splash = CloakedSplash::new(0x1234);

        assert_eq!(splash.poll(None, None), None);
        assert_eq!(splash.poll(None, None), Some(0x1234));
    }

    #[test]
    fn cloaked_splash_waits_for_the_requested_placement_to_land() {
        let mut splash = CloakedSplash::new(0x1234);
        let target = pos2(300.0, 260.0);
        let elsewhere = Some(eframe::egui::Rect::from_min_size(
            pos2(0.0, 0.0),
            vec2(350.0, 184.0),
        ));
        let landed = eframe::egui::Rect::from_min_size(target, vec2(350.0, 184.0));

        assert_eq!(splash.poll(Some(target), elsewhere), None);
        assert_eq!(splash.poll(Some(target), Some(landed)), Some(0x1234));
    }

    #[test]
    fn cloaked_splash_reveals_after_the_fallback_when_placement_never_lands() {
        let mut splash = CloakedSplash::new(0x1234);
        let target = pos2(300.0, 260.0);
        let elsewhere = Some(eframe::egui::Rect::from_min_size(
            pos2(0.0, 0.0),
            vec2(350.0, 184.0),
        ));

        assert_eq!(splash.poll(Some(target), elsewhere), None);
        for _ in 2..SPLASH_REVEAL_FALLBACK_PASSES {
            assert_eq!(splash.poll(Some(target), elsewhere), None);
        }
        assert_eq!(splash.poll(Some(target), elsewhere), Some(0x1234));
    }

    #[test]
    fn placement_tolerance_accepts_rounding_but_not_a_different_position() {
        let target = pos2(300.0, 260.0);

        assert!(placement_landed(pos2(300.5, 259.5), target));
        assert!(placement_landed(target, target));
        assert!(!placement_landed(pos2(301.5, 260.0), target));
        assert!(!placement_landed(pos2(300.0, 258.5), target));
    }

    #[test]
    fn splash_placement_target_is_recorded_and_cleared_when_the_splash_ends() {
        use rappel_core::SettingsKeeper;
        use rappel_core::{CursorMonitor, WorkArea};
        use rappel_ui_shell::{FrameEvents, UiShell};

        let mut shell = UiShell::new(SettingsKeeper::load(None));
        shell.begin_splash_launch();
        assert_eq!(shell.splash_placement_target(), None);

        let ctx = eframe::egui::Context::default();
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
        assert_eq!(shell.splash_placement_target(), Some(pos2(785.0, 424.0)));

        let cancel_ctx = eframe::egui::Context::default();
        shell.logic(
            &cancel_ctx,
            FrameEvents {
                keybind_pressed: true,
                ..Default::default()
            },
        );
        assert_eq!(shell.splash_placement_target(), None);
    }

    #[test]
    fn transparent_windows_clear_color_is_fully_transparent() {
        assert_eq!(TRANSPARENT_CLEAR_COLOR, [0.0, 0.0, 0.0, 0.0]);
    }

    #[test]
    fn opaque_windows_clear_color_uses_panel_fill_with_opaque_alpha() {
        let visuals = eframe::egui::Visuals {
            panel_fill: eframe::egui::Color32::from_rgba_premultiplied(10, 20, 30, 128),
            ..Default::default()
        };

        assert_eq!(
            picker_clear_color(&visuals),
            [10.0 / 255.0, 20.0 / 255.0, 30.0 / 255.0, 1.0]
        );
    }

    #[test]
    fn splash_repaint_delay_wins_over_hidden_poll() {
        let splash = Duration::from_millis(16);

        assert_eq!(
            repaint_delay(Some(splash), WindowExposure::Hidden),
            Some(splash)
        );
    }

    #[test]
    fn hidden_window_repaints_at_the_poll_interval_without_a_splash() {
        assert_eq!(
            repaint_delay(None, WindowExposure::Hidden),
            Some(Duration::from_millis(100))
        );
    }

    #[test]
    fn visible_picker_without_a_splash_delay_requests_no_repaint() {
        assert_eq!(repaint_delay(None, WindowExposure::Shown), None);
    }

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

    struct TempDir(PathBuf);

    impl TempDir {
        fn new(test: &str) -> Self {
            static NEXT: AtomicU32 = AtomicU32::new(0);
            let path = std::env::temp_dir().join(format!(
                "rappel-diagnostics-{}-{test}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            fs::create_dir_all(&path).unwrap();
            Self(path)
        }

        fn diagnostics_path(&self) -> PathBuf {
            self.0.join(DIAGNOSTICS_FILE)
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn diagnostics_writer(dir: &TempDir) -> (PathBuf, impl tracing::Subscriber) {
        let file = dir.diagnostics_path();
        let subscriber = open_diagnostics_subscriber(&file).expect("diagnostics file ready");
        (file, subscriber)
    }

    #[test]
    fn diagnostics_events_are_written_to_the_given_path() {
        let dir = TempDir::new("explicit-writer");
        let file = dir.0.join("nested").join("diagnostics.log");
        fs::create_dir_all(file.parent().unwrap()).unwrap();

        let subscriber = open_diagnostics_subscriber(&file).expect("diagnostics file ready");
        tracing::subscriber::with_default(subscriber, || {
            tracing::error!("clipboard write failed: denied");
        });

        let text = fs::read_to_string(&file).unwrap();
        assert!(text.contains("ERROR"), "{text}");
        assert!(text.contains("clipboard write failed: denied"), "{text}");
        assert!(!dir.0.join("nested").join(DIAGNOSTICS_FILE).exists());
    }

    #[test]
    fn the_diagnostics_file_is_truncated_at_the_given_path() {
        let dir = TempDir::new("explicit-path");
        let file = dir.0.join("nested").join("diagnostics.log");
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(&file, "stale content\n").unwrap();

        let _subscriber = open_diagnostics_subscriber(&file).expect("diagnostics file ready");

        assert_eq!(fs::read_to_string(&file).unwrap(), "");
        assert!(!dir.0.join("nested").join(DIAGNOSTICS_FILE).exists());
    }

    #[test]
    fn diagnostics_file_records_only_errors_after_truncating() {
        let dir = TempDir::new("errors");
        fs::write(dir.diagnostics_path(), "stale content\n").unwrap();

        let (file, subscriber) = diagnostics_writer(&dir);
        tracing::subscriber::with_default(subscriber, || {
            tracing::info!("clipboard write failed: filtered");
            tracing::error!("clipboard write failed: denied");
            tracing::error!("clipboard monitor did not start: busy");
            tracing::error!("could not persist window size: io");
            tracing::error!("could not persist settings: io");
        });

        let text = fs::read_to_string(&file).unwrap();
        let lines: Vec<_> = text.lines().filter(|line| !line.is_empty()).collect();
        assert_eq!(lines.len(), 4, "{text}");
        for (line, message) in lines.iter().zip([
            "clipboard write failed: denied",
            "clipboard monitor did not start: busy",
            "could not persist window size: io",
            "could not persist settings: io",
        ]) {
            assert!(line.contains("ERROR"), "{line}");
            assert!(line.contains(message), "{line}");
        }
    }

    #[test]
    fn unopenable_diagnostics_file_yields_no_subscriber() {
        let dir = TempDir::new("unopenable");
        let blocker = dir.0.join("not-a-directory");
        fs::write(&blocker, "block").unwrap();

        assert!(open_diagnostics_subscriber(&blocker.join(DIAGNOSTICS_FILE)).is_none());
    }

    #[test]
    fn a_path_without_a_parent_or_file_name_yields_no_subscriber() {
        assert!(open_diagnostics_subscriber(Path::new("")).is_none());
        assert!(open_diagnostics_subscriber(Path::new("..")).is_none());
    }

    fn panic_hook_lock() -> MutexGuard<'static, ()> {
        static LOCK: Mutex<()> = Mutex::new(());
        LOCK.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    #[test]
    fn installed_panic_hook_reports_once_and_chains() {
        let _guard = panic_hook_lock();
        let dir = TempDir::new("panic");
        let (file, subscriber) = diagnostics_writer(&dir);

        let original_hook = std::panic::take_hook();
        let previous_calls = Arc::new(AtomicUsize::new(0));
        let previous_calls_for_hook = Arc::clone(&previous_calls);
        std::panic::set_hook(Box::new(move |_| {
            previous_calls_for_hook.fetch_add(1, Ordering::Relaxed);
        }));
        install_panic_hook();

        tracing::subscriber::with_default(subscriber, || {
            let outcome = std::panic::catch_unwind(|| panic!("synthetic panic payload"));
            assert!(outcome.is_err());
        });

        std::panic::set_hook(original_hook);
        assert_eq!(previous_calls.load(Ordering::Relaxed), 1);

        let text = fs::read_to_string(&file).unwrap();
        let errors: Vec<_> = text.lines().filter(|line| line.contains("ERROR")).collect();
        assert_eq!(errors.len(), 1, "{text}");
        let event = errors[0];
        assert!(event.contains("synthetic panic payload"), "{event}");
        assert!(event.contains("panic.file="), "{event}");
        assert!(event.contains("panic.line="), "{event}");
        assert!(event.contains("panic.column="), "{event}");
        assert!(event.contains("backtrace="), "{event}");
    }

    #[test]
    fn panic_hook_without_subscriber_still_chains() {
        let _guard = panic_hook_lock();
        let original_hook = std::panic::take_hook();
        let previous_calls = Arc::new(AtomicUsize::new(0));
        let previous_calls_for_hook = Arc::clone(&previous_calls);
        std::panic::set_hook(Box::new(move |_| {
            previous_calls_for_hook.fetch_add(1, Ordering::Relaxed);
        }));
        install_panic_hook();

        let outcome = std::panic::catch_unwind(|| panic!("no subscriber"));
        std::panic::set_hook(original_hook);

        assert!(outcome.is_err());
        assert_eq!(previous_calls.load(Ordering::Relaxed), 1);
    }

    use eframe::egui::{
        Key, Modifiers, PointerButton, Pos2, RawInput, Rect, RequestRepaintInfo, Shape,
        ViewportCommand, ViewportId,
    };
    use rappel_core::{
        CapturedContent, CursorMonitor, Keybind, KeybindChange, KeybindKey, KeybindModifiers,
        KeybindRegistration, NativeShell, RestoreOutcome, SettingsKeeper, ShellError, SizeBudget,
        WorkArea,
    };
    use rappel_ui_shell::UiShell;

    use super::fake_shell::FakeShell;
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
        assert!(
            repaints
                .lock()
                .unwrap()
                .iter()
                .any(|info| info.delay == Duration::ZERO),
            "the stored wake signal did not request an immediate repaint"
        );

        let first = run_app_frame(&mut app, &ctx, Vec::new());
        assert_eq!(app.native.remaining_keybind_registrations(), 0);
        assert_eq!(app.native.drain_counts().keybind_registrations_taken, 1);
        find_app_text(&first.texts, "Settings");

        let first_escape = run_app_frame(
            &mut app,
            &ctx,
            key_app_event(Key::Escape, None, Modifiers::NONE),
        );
        assert_eq!(app.native.hide_count(), 0);
        assert!(!app.shell.is_hidden());
        assert!(
            !first_escape
                .commands
                .iter()
                .any(|command| matches!(command, ViewportCommand::Visible(false)))
        );
        assert!(
            !first_escape
                .texts
                .iter()
                .any(|text| text.text == "Settings")
        );

        let second_escape = run_app_frame(
            &mut app,
            &ctx,
            key_app_event(Key::Escape, None, Modifiers::NONE),
        );
        assert_eq!(app.native.hide_count(), 1);
        assert!(app.shell.is_hidden());
        assert!(
            second_escape
                .commands
                .iter()
                .any(|command| matches!(command, ViewportCommand::Visible(false)))
        );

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
        let (ctx, _repaints) = app_test_context();
        let mut app = App::new(UiShell::new(SettingsKeeper::load(None)), FakeShell::new());
        let _ = run_app_frame(&mut app, &ctx, Vec::new());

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
        let (ctx, _repaints) = app_test_context();
        let mut app = App::new(UiShell::new(SettingsKeeper::load(None)), FakeShell::new());
        let _ = run_app_frame(&mut app, &ctx, Vec::new());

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
        let (ctx, _repaints) = app_test_context();
        let mut app = App::new(UiShell::new(SettingsKeeper::load(None)), FakeShell::new());
        let _ = run_app_frame(&mut app, &ctx, Vec::new());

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
    fn workspace_exposure_and_concealment_edges_reach_the_ui_shell() {
        let (ctx, _repaints) = app_test_context();
        let mut app = App::new(UiShell::new(SettingsKeeper::load(None)), FakeShell::new());
        let _ = run_app_frame(&mut app, &ctx, Vec::new());
        let settled = app.native.drain_counts();

        app.native.set_workspace_changed(true);
        let hidden = run_app_frame(&mut app, &ctx, Vec::new());
        let after_workspace = app.native.drain_counts();
        assert_eq!(
            after_workspace.workspace_change_calls,
            settled.workspace_change_calls + 1
        );
        assert_eq!(
            after_workspace.window_exposed_calls,
            settled.window_exposed_calls + 1
        );
        assert_eq!(
            after_workspace.window_concealed_calls,
            settled.window_concealed_calls + 1
        );
        assert_eq!(
            after_workspace.workspace_changes_taken,
            settled.workspace_changes_taken + 1
        );
        assert_eq!(
            after_workspace.window_exposures_taken,
            settled.window_exposures_taken
        );
        assert_eq!(
            after_workspace.window_concealments_taken,
            settled.window_concealments_taken
        );
        assert!(!app.native.workspace_changed_armed());
        assert_eq!(app.native.hide_count(), 1);
        assert!(app.shell.is_hidden());
        assert!(
            hidden
                .commands
                .iter()
                .any(|command| matches!(command, ViewportCommand::Visible(false)))
        );

        app.native.set_window_exposed(true);
        let exposed = run_app_frame(&mut app, &ctx, Vec::new());
        let after_exposed = app.native.drain_counts();
        assert_eq!(
            after_exposed.workspace_change_calls,
            after_workspace.workspace_change_calls + 1
        );
        assert_eq!(
            after_exposed.window_exposed_calls,
            after_workspace.window_exposed_calls + 1
        );
        assert_eq!(
            after_exposed.window_concealed_calls,
            after_workspace.window_concealed_calls + 1
        );
        assert_eq!(
            after_exposed.workspace_changes_taken,
            after_workspace.workspace_changes_taken
        );
        assert_eq!(
            after_exposed.window_exposures_taken,
            after_workspace.window_exposures_taken + 1
        );
        assert_eq!(
            after_exposed.window_concealments_taken,
            after_workspace.window_concealments_taken
        );
        assert!(!app.native.window_exposed_armed());
        assert!(!app.shell.is_hidden());
        assert_eq!(app.native.summon_count(), 0);
        assert_eq!(app.native.hide_count(), 1);
        assert!(
            !exposed
                .commands
                .iter()
                .any(|command| matches!(command, ViewportCommand::Visible(_)))
        );

        app.native.set_window_concealed(true);
        let concealed = run_app_frame(&mut app, &ctx, Vec::new());
        let after_concealed = app.native.drain_counts();
        assert_eq!(
            after_concealed.workspace_change_calls,
            after_exposed.workspace_change_calls + 1
        );
        assert_eq!(
            after_concealed.window_exposed_calls,
            after_exposed.window_exposed_calls + 1
        );
        assert_eq!(
            after_concealed.window_concealed_calls,
            after_exposed.window_concealed_calls + 1
        );
        assert_eq!(
            after_concealed.workspace_changes_taken,
            after_exposed.workspace_changes_taken
        );
        assert_eq!(
            after_concealed.window_exposures_taken,
            after_exposed.window_exposures_taken
        );
        assert_eq!(
            after_concealed.window_concealments_taken,
            after_exposed.window_concealments_taken + 1
        );
        assert!(!app.native.window_concealed_armed());
        assert!(app.shell.is_hidden());
        assert_eq!(app.native.summon_count(), 0);
        assert_eq!(app.native.hide_count(), 1);
        assert!(
            !concealed
                .commands
                .iter()
                .any(|command| matches!(command, ViewportCommand::Visible(_)))
        );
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
        assert_eq!(
            frame.commands,
            vec![
                ViewportCommand::OuterPosition(pos2(560.0, 216.0)),
                ViewportCommand::Visible(true),
                ViewportCommand::Focus,
            ]
        );
        assert_eq!(app.native.cursor_monitor_calls(), 1);

        let (none_ctx, _none_repaints) = app_test_context();
        let mut none_app = App::new(UiShell::new(SettingsKeeper::load(None)), FakeShell::new());
        let none_frame = run_app_frame(&mut none_app, &none_ctx, Vec::new());
        assert_eq!(
            none_frame.commands,
            vec![ViewportCommand::Visible(true), ViewportCommand::Focus,]
        );
        assert_eq!(none_app.native.cursor_monitor_calls(), 1);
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
        assert!(
            repaints
                .lock()
                .unwrap()
                .iter()
                .any(|info| info.delay == Duration::ZERO),
            "the failed write did not request a zero-delay repaint"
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
        let (ctx, _repaints) = app_test_context();
        let mut app = App::new(UiShell::new(SettingsKeeper::load(None)), FakeShell::new());
        let initial = run_app_frame(&mut app, &ctx, Vec::new());
        let settled = click_gear_to_open_settings(&mut app, &ctx, &initial);
        let field = find_app_text(&settled.texts, "alt+backquote").centre;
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
        let (ctx, _repaints) = app_test_context();
        let mut app = App::new(UiShell::new(SettingsKeeper::load(None)), FakeShell::new());
        let initial = run_app_frame(&mut app, &ctx, Vec::new());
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
    fn exit_shuts_down_the_shell() {
        let (ctx, _repaints) = app_test_context();
        let mut app = App::new(UiShell::new(SettingsKeeper::load(None)), FakeShell::new());
        let _ = run_app_frame(&mut app, &ctx, Vec::new());
        assert_eq!(app.native.shutdown_count(), 0);

        app.exit();

        assert_eq!(app.native.shutdown_count(), 1);
    }
}
