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
    CapturedContent, KeybindRegistration, RestoreOutcome, SettingsKeeper, SettingsStore, SizeBudget,
};
#[cfg(target_os = "linux")]
use rappel_core::{WINDOW_HEIGHT_RANGE, WINDOW_WIDTH_RANGE};
use rappel_ui_shell::{FrameEvents, UiShell, VisibilityCommand};
#[cfg(target_os = "windows")]
use raw_window_handle::HasWindowHandle;
#[cfg(any(target_os = "windows", test))]
use raw_window_handle::RawWindowHandle;

#[cfg(target_os = "linux")]
use rappel_linux_shell::{LinuxShell, WakeSignal};
#[cfg(target_os = "windows")]
use rappel_windows_shell::{WakeSignal, WindowsShell};
#[cfg(target_os = "windows")]
use winit::platform::windows::WindowExtWindows as _;

#[cfg(target_os = "windows")]
mod tray;

mod paths;

#[cfg(target_os = "windows")]
type NativeShell = WindowsShell;
#[cfg(target_os = "linux")]
type NativeShell = LinuxShell;

/// Reports a registration outcome available synchronously: on Linux only an
/// immediate failure has a value, while asynchronous outcomes land through the
/// drain; on Windows every registration is synchronous.
#[cfg(target_os = "linux")]
fn report_immediate_keybind(shell: &mut UiShell, registration: Option<KeybindRegistration>) {
    if let Some(registration) = registration {
        shell.report_keybind_registration(registration);
    }
}

#[cfg(target_os = "windows")]
fn report_immediate_keybind(shell: &mut UiShell, registration: KeybindRegistration) {
    shell.report_keybind_registration(registration);
}

#[cfg(any(target_os = "windows", test))]
const SPLASH_SIZE: [f32; 2] = [350.0, 184.0];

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
/// shadow and then re-apply the DWM per-pixel alpha opt-in, which the
/// windowing layer never repeats after the hidden window is shown.
#[cfg(any(target_os = "windows", test))]
fn configure_splash_window(
    handle: Result<RawWindowHandle, raw_window_handle::HandleError>,
    disable_undecorated_shadow: impl FnOnce(),
    enable_transparent_background: impl FnOnce(isize) -> Result<(), i32>,
) {
    disable_undecorated_shadow();
    let Some(hwnd) = handle.ok().and_then(win32_hwnd) else {
        return;
    };
    if let Err(code) = enable_transparent_background(hwnd) {
        tracing::error!(
            "could not enable transparent window background: HRESULT 0x{:08X}",
            code as u32
        );
    }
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

struct App {
    shell: UiShell,
    native: NativeShell,
    /// The Size budget the native shell last received, so an unchanged
    /// settings value never reaches it again.
    applied_size_budget: SizeBudget,
    /// Outcomes produced by a write that failed to queue, waiting to enter the
    /// UI as frame input on the next logic pass.
    queued_restore_outcomes: Vec<RestoreOutcome>,
    // The icon is presence-only: dropping the adapter removes it on exit.
    #[cfg(target_os = "windows")]
    tray: Option<tray::TrayAdapter>,
}

impl App {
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
    /// shows without further input. On Linux only an immediate failure is
    /// reported here; an accepted request's outcome lands through the
    /// registration drain.
    fn flush_keybind_changes(&mut self, ctx: &egui::Context) {
        while let Some(change) = self.shell.take_keybind_change() {
            let registration = self.native.rebind_keybind(&change);
            report_immediate_keybind(&mut self.shell, registration);
            ctx.request_repaint();
        }
    }

    /// Hands the visibility the executed steps left to the shell.
    fn flush_visibility(&mut self) {
        while let Some(command) = self.shell.take_pending_visibility() {
            self.apply_visibility(command);
        }
    }

    /// Hands a changed Size budget to the native shell; a changed budget
    /// applies to the next capture, never to one already taken.
    ///
    /// This is the one shared call the composition root makes on both
    /// platforms, and the Linux shell accepts it as a documented no-op.
    fn flush_size_budget(&mut self) {
        let budget = self.shell.settings().size_budget;
        if budget == self.applied_size_budget {
            return;
        }
        self.native.set_size_budget(budget);
        self.applied_size_budget = budget;
    }

    /// Linux accepted requests report their asynchronous outcome —
    /// `Registered` or `Failed` — on a channel drained here, feeding the same
    /// shared registration report an immediate outcome uses.
    #[cfg(target_os = "linux")]
    fn flush_keybind_reports(&mut self, ctx: &egui::Context) {
        while let Some(registration) = self.native.take_keybind_registration() {
            self.shell.report_keybind_registration(registration);
            ctx.request_repaint();
        }
    }

    /// Windows reports every registration synchronously; nothing lands after
    /// the fact.
    #[cfg(target_os = "windows")]
    fn flush_keybind_reports(&mut self, _ctx: &egui::Context) {}

    /// Linux forwards the net intent to the shell. A summon's own focus churn
    /// is deferred and verified by the adapter, so it never hides the fresh
    /// summon.
    #[cfg(target_os = "linux")]
    fn apply_visibility(&mut self, command: VisibilityCommand) {
        match command {
            VisibilityCommand::Summon => self.native.summon(),
            VisibilityCommand::Hide => self.native.hide(),
        }
    }

    /// Windows discards it — the viewport commands already do the work there.
    #[cfg(target_os = "windows")]
    fn apply_visibility(&mut self, _command: VisibilityCommand) {}

    /// Hands shell-staged commands to the adapters. Called after both `logic`
    /// and `ui` so a selection made on the frame the window hides still writes.
    fn flush_shell_commands(&mut self, ctx: &egui::Context) {
        self.flush_writes(ctx);
        self.flush_keybind_changes(ctx);
        self.flush_keybind_reports(ctx);
        self.flush_visibility();
        self.flush_size_budget();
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
}

impl eframe::App for App {
    #[cfg(target_os = "windows")]
    fn clear_color(&self, visuals: &egui::Visuals) -> [f32; 4] {
        if self.shell.uses_transparent_clear() {
            TRANSPARENT_CLEAR_COLOR
        } else {
            picker_clear_color(visuals)
        }
    }

    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        let restore_outcomes = self.take_restore_outcomes();
        // Both shells hand over the whole capture they observed.
        let mut captures: Vec<CapturedContent> = Vec::new();
        while let Some(content) = self.native.try_take_capture() {
            captures.push(content);
        }
        // The focus event is real egui input on every platform. On Linux the
        // edge first passes the adapter's post-summon churn guard: an edge the
        // guard covers is deferred and verified by a background confirmation
        // instead of being dropped blind, and a confirmed verdict is reported
        // back as a genuine loss so the hide proceeds.
        #[cfg(target_os = "linux")]
        let focus_lost = {
            let edge = ctx.input(|input| focus_lost(&input.events));
            self.native.take_focus_lost(edge)
        };
        #[cfg(target_os = "windows")]
        let focus_lost = ctx.input(|input| focus_lost(&input.events));
        self.shell.logic(
            ctx,
            FrameEvents {
                restore_outcomes,
                captures,
                keybind_pressed: self.native.try_take_keybind(),
                cursor_monitor: self.native.cursor_monitor(),
                focus_lost,
                // The workspace watcher raises this on the compositor's
                // workspace events. Other platforms leave the field at its
                // false default.
                #[cfg(target_os = "linux")]
                workspace_changed: self.native.try_take_workspace_change(),
                // The same watcher raises the exposure and concealment edges
                // when the hidden window is shown on or taken off the
                // compositor. Other platforms leave both at their false
                // default.
                #[cfg(target_os = "linux")]
                window_exposed: self.native.try_take_window_exposed(),
                #[cfg(target_os = "linux")]
                window_concealed: self.native.try_take_window_concealed(),
                // The tray edges stay Windows-only.
                #[cfg(target_os = "windows")]
                tray_clicked: self
                    .tray
                    .as_ref()
                    .is_some_and(tray::TrayAdapter::try_take_click),
                #[cfg(target_os = "windows")]
                quit_requested: self
                    .tray
                    .as_ref()
                    .is_some_and(tray::TrayAdapter::try_take_quit),
                ..FrameEvents::default()
            },
        );
        #[cfg(target_os = "windows")]
        self.schedule_repaint(ctx);
        self.flush_shell_commands(ctx);
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        self.shell.ui(ui);
        #[cfg(target_os = "windows")]
        self.schedule_repaint(ui.ctx());
        self.flush_shell_commands(ui.ctx());
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        self.native.shutdown();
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
            {
                let window = cc.winit_window();
                configure_splash_window(
                    cc.window_handle().map(|handle| handle.as_raw()),
                    || {
                        if let Some(window) = window {
                            window.set_undecorated_shadow(false);
                        }
                    },
                    rappel_windows_shell::enable_transparent_background,
                );
            }
            rappel_ui_shell::install_fonts(&cc.egui_ctx);
            rappel_ui_shell::install_style(&cc.egui_ctx);
            rappel_ui_shell::install_input_options(&cc.egui_ctx);

            let mut native = NativeShell::new();
            let ctx = cc.egui_ctx.clone();
            let wake: WakeSignal = Arc::new(move || ctx.request_repaint());
            let size_budget = keeper.values().size_budget;
            if let Err(error) = native.start(wake, size_budget) {
                tracing::error!("clipboard monitor did not start: {error}");
            }
            let registration = native.start_keybind(&keeper.values().keybind);
            let mut shell = UiShell::new(keeper);
            #[cfg(target_os = "linux")]
            shell.apply_interface_scale(&cc.egui_ctx);
            #[cfg(target_os = "windows")]
            shell.begin_splash_launch();
            report_immediate_keybind(&mut shell, registration);

            #[cfg(target_os = "windows")]
            let tray = match tray::TrayAdapter::start() {
                Ok(adapter) => Some(adapter),
                Err(error) => {
                    tracing::error!("tray icon did not start: {error}");
                    None
                }
            };

            Ok(Box::new(App {
                shell,
                native,
                applied_size_budget: size_budget,
                queued_restore_outcomes: Vec::new(),
                #[cfg(target_os = "windows")]
                tray,
            }))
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
        TRANSPARENT_CLEAR_COLOR, WindowExposure, configure_splash_window, focus_lost,
        install_panic_hook, open_diagnostics_subscriber, picker_clear_color, repaint_delay,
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
    fn splash_window_setup_disables_shadow_before_reapplying_dwm_transparency() {
        use std::cell::RefCell;
        use std::num::NonZeroIsize;

        let hwnd = NonZeroIsize::new(0x1234).expect("non-zero handle");
        let events = RefCell::new(Vec::new());

        configure_splash_window(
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
        );

        assert_eq!(*events.borrow(), ["shadow", "transparency"]);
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

            configure_splash_window(
                handle,
                || shadow_disabled.set(true),
                |_| {
                    transparency_called.set(true);
                    Ok(())
                },
            );

            assert!(shadow_disabled.get());
            assert!(!transparency_called.get());
        }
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
}
