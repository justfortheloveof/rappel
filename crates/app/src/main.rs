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
#[cfg(target_os = "linux")]
use rappel_linux_shell::{GuardAcquisition, SingleInstanceError, SingleInstanceGuard, acquire};
use rappel_ui_shell::{FrameEvents, UiShell, VisibilityCommand};
#[cfg(target_os = "windows")]
use rappel_windows_shell::{
    GuardAcquisition, SingleInstanceError, SingleInstanceGuard, acquire, show_fatal_notice,
};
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
    start(
        acquire(),
        paths::from_user_directories,
        run_app,
        show_fatal_notice,
    )
}

fn start(
    acquisition: GuardAcquisition,
    resolve_paths: impl FnOnce() -> Option<paths::DataPaths>,
    app: impl FnOnce(Option<&paths::DataPaths>) -> eframe::Result,
    notify: impl FnOnce(&str),
) -> eframe::Result {
    let held: Result<SingleInstanceGuard, SingleInstanceError> = match acquisition {
        GuardAcquisition::AlreadyRunning => return Ok(()),
        GuardAcquisition::Acquired(guard) => Ok(guard),
        GuardAcquisition::Failed(error) => Err(error),
    };
    // Resolved once at startup: the settings store and the diagnostics file
    // are built from the same pair. When the user directories cannot be
    // resolved, the app runs with shipped defaults and no diagnostics file.
    let paths = resolve_paths();
    // `held` stays alive until this scope ends, so an acquired guard covers
    // the whole startup run and drops on return or unwind.
    startup::run(
        paths.as_ref().map(paths::DataPaths::diagnostics),
        || {
            if let Err(error) = &held {
                tracing::error!("single-instance guard unavailable: {error}");
            }
            app(paths.as_ref())
        },
        notify,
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

#[cfg(all(test, target_os = "linux"))]
mod single_instance_tests {
    use std::cell::Cell;
    use std::fs::{self, File};
    use std::panic::{AssertUnwindSafe, catch_unwind};
    use std::path::{Path, PathBuf};
    use std::process::Command;

    use rappel_linux_shell::{GuardAcquisition, SingleInstanceGuard, acquire_at};

    use crate::diagnostics_fixture::TempDir;
    use crate::paths::{self, DataPaths, PREVIOUS_DIAGNOSTICS_FILE};
    use crate::start;
    use crate::startup::{NO_CONSOLE, diagnostics_subscriber, open_diagnostics_file};

    const ISOLATED_ENV: &str = "RAPPEL_SINGLE_INSTANCE_TEST_CHILD";

    /// Each test runs in its own process because `start` reaches the
    /// process-global panic hook and subscriber; that keeps these tests
    /// deterministic alongside the other startup tests.
    fn isolated(name: &str, body: impl FnOnce()) {
        if std::env::var_os(ISOLATED_ENV).is_some() {
            body();
            return;
        }
        let full_name = format!("single_instance_tests::{name}");
        let output = Command::new(std::env::current_exe().expect("the test executable"))
            .arg("--exact")
            .arg(&full_name)
            .env(ISOLATED_ENV, "1")
            .output()
            .expect("run the isolated test");
        let stdout = String::from_utf8_lossy(&output.stdout);
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(
            output.status.success() && stdout.contains(&format!("test {full_name} ... ok")),
            "isolated test {full_name} failed\nstatus: {}\nstdout:\n{stdout}\nstderr:\n{stderr}",
            output.status
        );
    }

    fn acquired_guard(path: &Path) -> SingleInstanceGuard {
        match acquire_at(path) {
            GuardAcquisition::Acquired(guard) => guard,
            GuardAcquisition::AlreadyRunning => panic!("expected Acquired, already running"),
            GuardAcquisition::Failed(error) => panic!("expected Acquired, failed: {error}"),
        }
    }

    fn failed_error(acquisition: &GuardAcquisition) -> String {
        match acquisition {
            GuardAcquisition::Failed(error) => error.to_string(),
            GuardAcquisition::Acquired(_) => panic!("expected Failed, acquired the guard"),
            GuardAcquisition::AlreadyRunning => panic!("expected Failed, already running"),
        }
    }

    fn temp_paths(dir: &TempDir) -> DataPaths {
        paths::resolve(
            &dir.0.join("config"),
            &dir.0.join("local"),
            Some(&dir.0.join("state")),
        )
    }

    fn scoped_diagnostics(path: &Path) -> impl tracing::Subscriber {
        diagnostics_subscriber(open_diagnostics_file(path), NO_CONSOLE)
    }

    fn error_lines(text: &str) -> Vec<&str> {
        text.lines().filter(|line| line.contains("ERROR")).collect()
    }

    fn tree_snapshot(root: &Path) -> Vec<(PathBuf, Option<Vec<u8>>)> {
        fn visit(root: &Path, dir: &Path, entries: &mut Vec<(PathBuf, Option<Vec<u8>>)>) {
            let mut children: Vec<_> = fs::read_dir(dir)
                .expect("read directory")
                .map(|entry| entry.expect("directory entry").path())
                .collect();
            children.sort();
            for path in children {
                let relative = path
                    .strip_prefix(root)
                    .expect("path under snapshot root")
                    .to_path_buf();
                if path.is_dir() {
                    entries.push((relative, None));
                    visit(root, &path, entries);
                } else {
                    entries.push((relative, Some(fs::read(&path).expect("read file"))));
                }
            }
        }

        let mut entries = Vec::new();
        visit(root, root, &mut entries);
        entries
    }

    #[test]
    fn already_running_skips_paths_and_app() {
        isolated("already_running_skips_paths_and_app", || {
            let dir = TempDir::new("already-running-skip");
            let lock_path = dir.0.join("rappel.lock");
            let held = acquired_guard(&lock_path);
            let acquisition = acquire_at(&lock_path);
            assert!(matches!(acquisition, GuardAcquisition::AlreadyRunning));

            let result = start(
                acquisition,
                || panic!("the paths resolver must not be called"),
                |_| panic!("the app runner must not be called"),
                |_| panic!("the fatal notice must not be called"),
            );

            assert!(result.is_ok(), "{result:?}");
            drop(held);
        });
    }

    #[test]
    fn already_running_leaves_diagnostics_and_settings_byte_identical() {
        isolated(
            "already_running_leaves_diagnostics_and_settings_byte_identical",
            || {
                let lock_dir = TempDir::new("already-running-lock");
                let key = TempDir::new("already-running-bytes");
                let paths = temp_paths(&key);
                fs::create_dir_all(paths.settings().parent().unwrap()).unwrap();
                fs::create_dir_all(paths.diagnostics().parent().unwrap()).unwrap();
                fs::write(paths.settings(), b"max_entries = 1000\n").unwrap();
                fs::write(paths.diagnostics(), b"last failure\n").unwrap();
                let previous = paths
                    .diagnostics()
                    .with_file_name(PREVIOUS_DIAGNOSTICS_FILE);
                fs::write(&previous, b"older failure\n").unwrap();
                let before = tree_snapshot(&key.0);

                let lock_path = lock_dir.0.join("rappel.lock");
                let held = acquired_guard(&lock_path);
                let acquisition = acquire_at(&lock_path);
                assert!(matches!(acquisition, GuardAcquisition::AlreadyRunning));

                let result = start(
                    acquisition,
                    || panic!("the paths resolver must not be called"),
                    |_| panic!("the app runner must not be called"),
                    |_| panic!("the fatal notice must not be called"),
                );

                assert!(result.is_ok(), "{result:?}");
                assert_eq!(tree_snapshot(&key.0), before);
                drop(held);
            },
        );
    }

    #[test]
    fn acquired_holds_the_guard_during_the_app_run_and_releases_after() {
        isolated(
            "acquired_holds_the_guard_during_the_app_run_and_releases_after",
            || {
                let dir = TempDir::new("acquired-hold");
                let lock_path = dir.0.join("rappel.lock");
                let acquisition = acquire_at(&lock_path);
                assert!(matches!(acquisition, GuardAcquisition::Acquired(_)));
                let paths = temp_paths(&dir);
                let resolver_calls = Cell::new(0);
                let mut notices = Vec::new();
                let subscriber = scoped_diagnostics(paths.diagnostics());

                let result = tracing::subscriber::with_default(subscriber, || {
                    start(
                        acquisition,
                        || {
                            resolver_calls.set(resolver_calls.get() + 1);
                            Some(paths.clone())
                        },
                        |_| {
                            let second = acquire_at(&lock_path);
                            assert!(
                                matches!(second, GuardAcquisition::AlreadyRunning),
                                "the guard must still be held during the app run"
                            );
                            Ok(())
                        },
                        |notice| notices.push(notice.to_owned()),
                    )
                });

                assert!(result.is_ok(), "{result:?}");
                assert_eq!(resolver_calls.get(), 1);
                assert!(notices.is_empty(), "{notices:?}");
                assert!(
                    matches!(acquire_at(&lock_path), GuardAcquisition::Acquired(_)),
                    "the guard must be released after start returns"
                );
                assert_eq!(fs::read_to_string(paths.diagnostics()).unwrap(), "");
            },
        );
    }

    #[test]
    fn failed_guard_logs_once_before_the_app_runs_and_starts() {
        isolated(
            "failed_guard_logs_once_before_the_app_runs_and_starts",
            || {
                let dir = TempDir::new("failed-log");
                let lock_path = dir.0.join("missing").join("rappel.lock");
                let acquisition = acquire_at(&lock_path);
                let expected_error = failed_error(&acquisition);
                assert!(
                    expected_error.starts_with("single-instance lock file could not be opened: "),
                    "{expected_error}"
                );
                let paths = temp_paths(&dir);
                let diagnostics = paths.diagnostics().to_path_buf();
                let subscriber = scoped_diagnostics(&diagnostics);
                let mut notices = Vec::new();

                let result = tracing::subscriber::with_default(subscriber, || {
                    start(
                        acquisition,
                        || Some(paths.clone()),
                        |observed| {
                            assert_eq!(
                                observed.map(DataPaths::diagnostics),
                                Some(diagnostics.as_path())
                            );
                            let text = fs::read_to_string(&diagnostics).unwrap();
                            let errors = error_lines(&text);
                            assert_eq!(errors.len(), 1, "{text}");
                            assert!(
                                text.contains(&format!(
                                    "single-instance guard unavailable: {expected_error}"
                                )),
                                "{text}"
                            );
                            Ok(())
                        },
                        |notice| notices.push(notice.to_owned()),
                    )
                });

                assert!(result.is_ok(), "{result:?}");
                assert!(notices.is_empty(), "{notices:?}");
                let text = fs::read_to_string(&diagnostics).unwrap();
                assert_eq!(error_lines(&text).len(), 1, "{text}");
            },
        );
    }

    #[test]
    fn failed_guard_without_diagnostics_path_still_logs_once_and_starts() {
        isolated(
            "failed_guard_without_diagnostics_path_still_logs_once_and_starts",
            || {
                let dir = TempDir::new("failed-console");
                let lock_path = dir.0.join("missing").join("rappel.lock");
                let acquisition = acquire_at(&lock_path);
                let expected_error = failed_error(&acquisition);
                let console = dir.0.join("console.txt");
                let subscriber =
                    diagnostics_subscriber(None, Some(File::create(&console).unwrap()));
                let mut notices = Vec::new();
                let ran = Cell::new(false);

                let result = tracing::subscriber::with_default(subscriber, || {
                    start(
                        acquisition,
                        || None,
                        |observed| {
                            assert!(observed.is_none());
                            ran.set(true);
                            Ok(())
                        },
                        |notice| notices.push(notice.to_owned()),
                    )
                });

                assert!(result.is_ok(), "{result:?}");
                assert!(ran.get(), "the app runner must execute");
                assert!(notices.is_empty(), "{notices:?}");
                let printed = fs::read_to_string(&console).unwrap();
                let errors = error_lines(&printed);
                assert_eq!(errors.len(), 1, "{printed}");
                assert!(
                    errors[0].contains(&format!(
                        "single-instance guard unavailable: {expected_error}"
                    )),
                    "{printed}"
                );
            },
        );
    }

    #[test]
    fn a_normal_start_logs_nothing() {
        isolated("a_normal_start_logs_nothing", || {
            let dir = TempDir::new("normal-start");
            let lock_path = dir.0.join("rappel.lock");
            let acquisition = acquire_at(&lock_path);
            assert!(matches!(acquisition, GuardAcquisition::Acquired(_)));
            let paths = temp_paths(&dir);
            let subscriber = scoped_diagnostics(paths.diagnostics());
            let mut notices = Vec::new();
            let ran = Cell::new(false);

            let result = tracing::subscriber::with_default(subscriber, || {
                start(
                    acquisition,
                    || Some(paths.clone()),
                    |observed| {
                        assert_eq!(
                            observed.map(DataPaths::diagnostics),
                            Some(paths.diagnostics())
                        );
                        ran.set(true);
                        Ok(())
                    },
                    |notice| notices.push(notice.to_owned()),
                )
            });

            assert!(result.is_ok(), "{result:?}");
            assert!(ran.get(), "the app runner must execute");
            assert!(notices.is_empty(), "{notices:?}");
            assert_eq!(fs::read_to_string(paths.diagnostics()).unwrap(), "");
        });
    }

    #[test]
    fn a_panicking_app_run_drops_the_guard() {
        isolated("a_panicking_app_run_drops_the_guard", || {
            let dir = TempDir::new("panicking-app");
            let lock_path = dir.0.join("rappel.lock");
            let acquisition = acquire_at(&lock_path);
            assert!(matches!(acquisition, GuardAcquisition::Acquired(_)));

            let original_hook = std::panic::take_hook();
            std::panic::set_hook(Box::new(|_| {}));
            let outcome = catch_unwind(AssertUnwindSafe(|| {
                start(
                    acquisition,
                    || None,
                    |_| panic!("synthetic runner panic"),
                    |_| {},
                )
            }));
            std::panic::set_hook(original_hook);

            let payload = outcome.expect_err("the panic is resumed through startup::run");
            assert_eq!(
                payload.downcast_ref::<&'static str>(),
                Some(&"synthetic runner panic")
            );
            assert!(
                matches!(acquire_at(&lock_path), GuardAcquisition::Acquired(_)),
                "the guard must be dropped while unwinding"
            );
        });
    }

    #[test]
    fn a_failing_app_run_drops_the_guard() {
        isolated("a_failing_app_run_drops_the_guard", || {
            let dir = TempDir::new("failing-app");
            let lock_path = dir.0.join("rappel.lock");
            let acquisition = acquire_at(&lock_path);
            assert!(matches!(acquisition, GuardAcquisition::Acquired(_)));
            let paths = temp_paths(&dir);
            let subscriber = scoped_diagnostics(paths.diagnostics());
            let mut notices = Vec::new();

            let result = tracing::subscriber::with_default(subscriber, || {
                start(
                    acquisition,
                    || Some(paths.clone()),
                    |_| Err(eframe::Error::AppCreation("synthetic failure".into())),
                    |notice| notices.push(notice.to_owned()),
                )
            });

            let error = result.expect_err("the app error is returned unchanged");
            match &error {
                eframe::Error::AppCreation(inner) => {
                    assert_eq!(inner.to_string(), "synthetic failure")
                }
                other => panic!("unexpected eframe error: {other:?}"),
            }
            assert_eq!(
                notices,
                [format!(
                    "Rappel ran into a problem and has to close.\n\n\
                     Details were saved to:\n{}",
                    paths.diagnostics().display()
                )]
            );
            assert!(
                matches!(acquire_at(&lock_path), GuardAcquisition::Acquired(_)),
                "the guard must be released after the failing run"
            );
            let text = fs::read_to_string(paths.diagnostics()).unwrap();
            let errors = error_lines(&text);
            assert_eq!(errors.len(), 1, "{text}");
            assert!(
                errors[0].contains("rappel stopped: app creation error: synthetic failure"),
                "{text}"
            );
        });
    }
}
