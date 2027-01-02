//! Composition root: load policy from the core, wire both adapters, run the UI.

#![cfg_attr(
    not(any(test, debug_assertions, feature = "dev-console")),
    windows_subsystem = "windows"
)]

use std::sync::Arc;

use eframe::egui;
use rappel_core::{
    CapturedContent, NativeShell, RestoreOutcome, SettingsKeeper, SettingsStore, SizeBudget,
    WakeSignal,
};
#[cfg(target_os = "linux")]
use rappel_core::{WINDOW_HEIGHT_RANGE, WINDOW_WIDTH_RANGE};
use rappel_ui_shell::{FrameEvents, UiShell, VisibilityCommand};
#[cfg(target_os = "windows")]
use rappel_windows_shell::show_fatal_notice;
#[cfg(all(target_os = "windows", not(test)))]
use raw_window_handle::HasWindowHandle;

#[cfg(target_os = "windows")]
mod tray;

mod paths;
mod startup;

#[cfg(test)]
mod diagnostics_fixture;
#[cfg(test)]
mod fake_shell;
#[cfg(any(target_os = "windows", test))]
mod root_window;

#[cfg(all(target_os = "windows", not(test)))]
type AppWindowPort = root_window::WindowsWindowPort;
#[cfg(test)]
type AppWindowPort = root_window::FakeWindowPort;

#[cfg(any(target_os = "windows", test))]
use root_window::{LogicPassInput, RootWindow, UiPassInput, WindowExposure};

#[cfg(target_os = "linux")]
type PlatformShell = rappel_linux_shell::LinuxShell;
#[cfg(target_os = "windows")]
type PlatformShell = rappel_windows_shell::WindowsShell;

/// Linux reports a fatal end on stderr only.
#[cfg(target_os = "linux")]
fn show_fatal_notice(_text: &str) {}

/// The window is frameless on every platform: no OS title bar, move or resize.
/// The taskbar flag applies at window creation only; a later change recreates
/// the window.
fn base_viewport() -> egui::ViewportBuilder {
    egui::ViewportBuilder::default()
        .with_title("Rappel")
        .with_decorations(false)
        .with_taskbar(false)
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
    #[cfg(any(target_os = "windows", test))]
    root_window: RootWindow<AppWindowPort>,
}

impl<S: NativeShell> App<S> {
    #[cfg(not(all(target_os = "windows", not(test))))]
    fn new(shell: UiShell, native: S) -> App<S> {
        App {
            applied_size_budget: shell.settings().size_budget,
            shell,
            native,
            queued_restore_outcomes: Vec::new(),
            #[cfg(target_os = "windows")]
            tray: None,
            #[cfg(any(target_os = "windows", test))]
            root_window: RootWindow::new(root_window::FakeWindowPort::new()),
        }
    }

    #[cfg(all(target_os = "windows", not(test)))]
    fn new(shell: UiShell, native: S, root_window: RootWindow<AppWindowPort>) -> App<S> {
        App {
            applied_size_budget: shell.settings().size_budget,
            shell,
            native,
            queued_restore_outcomes: Vec::new(),
            tray: None,
            root_window,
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
    fn flush_visibility(&mut self, ctx: &egui::Context) {
        while let Some(command) = self.shell.take_pending_visibility() {
            self.apply_visibility_command(ctx, command);
        }
    }

    fn apply_visibility_command(&mut self, ctx: &egui::Context, command: VisibilityCommand) {
        #[cfg(any(target_os = "windows", test))]
        {
            let effects = self.root_window.visibility_command(command);
            if let Some(delay) = effects.repaint_after {
                ctx.request_repaint_after(delay);
            }
        }
        match command {
            VisibilityCommand::Summon => {
                #[cfg(not(target_os = "windows"))]
                ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
                self.native.summon();
            }
            VisibilityCommand::Hide => {
                self.native.hide();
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
        self.flush_visibility(ctx);
        self.flush_size_budget();
    }

    #[cfg(any(target_os = "windows", test))]
    fn window_exposure(&self) -> WindowExposure {
        if self.shell.is_hidden() {
            WindowExposure::Hidden
        } else {
            WindowExposure::Shown
        }
    }

    fn frame_logic(&mut self, ctx: &egui::Context) {
        #[cfg(any(target_os = "windows", test))]
        self.root_window
            .restore_picker_shadow(self.shell.take_pending_shadow_restore());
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
        #[cfg(any(target_os = "windows", test))]
        {
            self.flush_visibility(ctx);
            let effects = self.root_window.logic_pass(LogicPassInput {
                splash_target: self
                    .shell
                    .splash_placement_target()
                    .map(|target| target.physical_position),
                picker_target: self
                    .shell
                    .picker_placement_target()
                    .map(|target| target.physical_position),
                splash_repaint_delay: self.shell.splash_repaint_delay(),
                exposure: self.window_exposure(),
            });
            if let Some(delay) = effects.repaint_after {
                ctx.request_repaint_after(delay);
            }
        }
        self.flush_shell_commands(ctx);
    }

    fn frame_ui(&mut self, ui: &mut egui::Ui) {
        self.shell.ui(ui);
        #[cfg(any(target_os = "windows", test))]
        {
            let effects = self.root_window.ui_pass(UiPassInput {
                splash_repaint_delay: self.shell.splash_repaint_delay(),
                exposure: self.window_exposure(),
            });
            if let Some(delay) = effects.repaint_after {
                ui.ctx().request_repaint_after(delay);
            }
        }
        self.flush_shell_commands(ui.ctx());
    }

    fn exit(&mut self) {
        self.shell.flush_settings();
        self.native.shutdown();
    }
}

impl<S: NativeShell> eframe::App for App<S> {
    #[cfg(any(target_os = "windows", test))]
    fn clear_color(&self, visuals: &egui::Visuals) -> [f32; 4] {
        self.root_window
            .clear_color(self.shell.uses_transparent_clear(), visuals)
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

fn build_app_parts<S: NativeShell>(
    mut native: S,
    keeper: SettingsKeeper,
    ctx: &egui::Context,
) -> (UiShell, S) {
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
    (shell, native)
}

#[cfg(all(target_os = "windows", not(test)))]
fn build_app<S: NativeShell>(
    native: S,
    keeper: SettingsKeeper,
    ctx: &egui::Context,
    root_window: RootWindow<AppWindowPort>,
) -> App<S> {
    let (shell, native) = build_app_parts(native, keeper, ctx);
    App::new(shell, native, root_window)
}

#[cfg(not(all(target_os = "windows", not(test))))]
fn build_app<S: NativeShell>(native: S, keeper: SettingsKeeper, ctx: &egui::Context) -> App<S> {
    let (shell, native) = build_app_parts(native, keeper, ctx);
    App::new(shell, native)
}

fn main() -> eframe::Result {
    // Resolved once at startup: the settings store and the diagnostics file
    // are built from the same pair. When the user directories cannot be
    // resolved, the app runs with shipped defaults and no diagnostics file.
    let paths = paths::from_user_directories();
    startup::run(
        paths.as_ref().map(|paths| paths.diagnostics()),
        || run_app(paths.as_ref()),
        show_fatal_notice,
    )
}

fn run_app(paths: Option<&paths::DataPaths>) -> eframe::Result {
    let store = paths.map(|paths| SettingsStore::at(paths.settings()));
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
    let viewport = root_window::splash_viewport();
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
            #[cfg(all(target_os = "windows", not(test)))]
            let root_window = RootWindow::new(root_window::WindowsWindowPort::new(
                cc.winit_window().cloned(),
                cc.window_handle().map(|handle| handle.as_raw()),
            ));
            rappel_ui_shell::install_fonts(&cc.egui_ctx);
            rappel_ui_shell::install_style(&cc.egui_ctx);
            rappel_ui_shell::install_input_options(&cc.egui_ctx);

            #[cfg(all(target_os = "windows", not(test)))]
            let app = build_app(PlatformShell::new(), keeper, &cc.egui_ctx, root_window);
            #[cfg(not(all(target_os = "windows", not(test))))]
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
                app
            };

            Ok(Box::new(app))
        }),
    )
}

#[cfg(test)]
mod tests;
