//! Composition root: load policy from the core, wire both adapters, run the UI.

#![cfg_attr(
    not(any(test, debug_assertions, feature = "dev-console")),
    windows_subsystem = "windows"
)]

use std::fs::{self, OpenOptions};
use std::path::{Path, PathBuf};
use std::sync::Arc;
#[cfg(target_os = "windows")]
use std::time::Duration;

use eframe::egui;
use rappel_core::{SettingsKeeper, SettingsStore, WINDOW_HEIGHT_RANGE, WINDOW_WIDTH_RANGE};
use rappel_ui_shell::{FrameEvents, UiShell, VisibilityCommand};

#[cfg(target_os = "linux")]
use rappel_linux_shell::{LinuxShell, WakeSignal};
#[cfg(target_os = "windows")]
use rappel_windows_shell::{WakeSignal, WindowsShell};

#[cfg(target_os = "windows")]
mod tray;

#[cfg(target_os = "windows")]
type NativeShell = WindowsShell;
#[cfg(target_os = "linux")]
type NativeShell = LinuxShell;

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
    // The icon is presence-only: dropping the adapter removes it on exit.
    #[cfg(target_os = "windows")]
    tray: Option<tray::TrayAdapter>,
}

impl App {
    fn flush_writes(&mut self) {
        while let Some(text) = self.shell.take_pending_write() {
            if let Err(error) = self.native.write(text) {
                tracing::error!("clipboard write failed: {error}");
            }
        }
    }

    /// A reported registration repaints, so a result landing after `ui`
    /// shows without further input.
    fn flush_keybind_changes(&mut self, ctx: &egui::Context) {
        while let Some(change) = self.shell.take_keybind_change() {
            let registration = self.native.rebind_keybind(&change);
            self.shell.report_keybind_registration(registration);
            ctx.request_repaint();
        }
    }

    /// Hands the visibility the executed steps left to the shell.
    fn flush_visibility(&mut self) {
        while let Some(command) = self.shell.take_pending_visibility() {
            self.apply_visibility(command);
        }
    }

    /// Linux registration failures that land after the fact — the denial of
    /// the one-shot re-request after a runtime revocation — arrive on a
    /// channel the keybind thread drains here, and feed the same shared
    /// registration report a synchronous failure uses.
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

    /// Linux forwards the net intent to the shell.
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
        self.flush_writes();
        self.flush_keybind_changes(ctx);
        self.flush_keybind_reports(ctx);
        self.flush_visibility();
    }
}

impl eframe::App for App {
    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        let mut captures = Vec::new();
        while let Some(text) = self.native.try_take_capture() {
            captures.push(text);
        }
        self.shell.logic(
            ctx,
            FrameEvents {
                captures,
                keybind_pressed: self.native.try_take_keybind(),
                cursor_monitor: self.native.cursor_monitor(),
                // The tray edges stay Windows-only; the focus event is real
                // egui input on every platform.
                focus_lost: ctx.input(|input| focus_lost(&input.events)),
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
        if self.shell.is_hidden() {
            // Hidden windows are painted at a throttled rate; keep asking
            // for frames so the global keybind is still polled.
            ctx.request_repaint_after(Duration::from_millis(100));
        }
        self.flush_shell_commands(ctx);
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        self.shell.ui(ui);
        self.flush_shell_commands(ui.ctx());
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        self.native.shutdown();
    }
}

const DIAGNOSTICS_FILE: &str = "rappel.log";

fn diagnostics_path(settings_path: &Path) -> PathBuf {
    settings_path.with_file_name(DIAGNOSTICS_FILE)
}

/// `tracing-appender` 0.2.5 opens with append+create and cannot truncate, so
/// clear the file before handing it to the rolling writer.
fn prepare_diagnostics_file(settings_path: &Path) -> Option<PathBuf> {
    let path = diagnostics_path(settings_path);
    let root = path.parent()?.to_path_buf();
    fs::create_dir_all(&root).ok()?;
    OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .open(&path)
        .ok()?;
    Some(root)
}

fn diagnostics_subscriber(root: &Path) -> impl tracing::Subscriber + use<> {
    let writer = tracing_appender::rolling::never(root, DIAGNOSTICS_FILE);
    tracing_subscriber::fmt()
        .with_max_level(tracing::Level::ERROR)
        .with_ansi(false)
        .with_writer(writer)
        .finish()
}

/// There is no single-instance guard: a second launch truncates the file held
/// open by the first process, and both append to it.
fn install_diagnostics(settings_path: &Path) {
    let Some(root) = prepare_diagnostics_file(settings_path) else {
        return;
    };
    let subscriber = diagnostics_subscriber(&root);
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
    let store = SettingsStore::default_path();
    if let Some(store) = &store {
        install_diagnostics(store.path());
    }
    install_panic_hook();
    let keeper = SettingsKeeper::load(store);
    let settings = keeper.values();

    let viewport = egui::ViewportBuilder::default()
        .with_title("Rappel")
        // The window is frameless on every platform: no OS title bar, move or resize.
        .with_decorations(false)
        // Applied at window creation only; a later change recreates the window.
        .with_taskbar(false)
        .with_inner_size([settings.window_width as f32, settings.window_height as f32])
        .with_min_inner_size([
            *WINDOW_WIDTH_RANGE.start() as f32,
            *WINDOW_HEIGHT_RANGE.start() as f32,
        ]);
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
            rappel_ui_shell::install_fonts(&cc.egui_ctx);
            rappel_ui_shell::install_style(&cc.egui_ctx);
            rappel_ui_shell::install_input_options(&cc.egui_ctx);

            let mut native = NativeShell::new();
            let ctx = cc.egui_ctx.clone();
            let wake: WakeSignal = Arc::new(move || ctx.request_repaint());
            if let Err(error) = native.start(wake) {
                tracing::error!("clipboard monitor did not start: {error}");
            }
            let registration = native.start_keybind(&keeper.values().keybind);
            let mut shell = UiShell::new(keeper);
            shell.report_keybind_registration(registration);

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

    use eframe::egui::{Event, pos2};

    use super::{
        diagnostics_path, diagnostics_subscriber, focus_lost, install_panic_hook,
        prepare_diagnostics_file,
    };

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

        fn settings_path(&self) -> PathBuf {
            self.0.join("settings.toml")
        }

        fn diagnostics_path(&self) -> PathBuf {
            diagnostics_path(&self.settings_path())
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn diagnostics_writer(dir: &TempDir) -> (PathBuf, impl tracing::Subscriber) {
        let root = prepare_diagnostics_file(&dir.settings_path()).expect("diagnostics file ready");
        (dir.diagnostics_path(), diagnostics_subscriber(&root))
    }

    #[test]
    fn diagnostics_file_sits_beside_settings() {
        let path = diagnostics_path(Path::new("/roaming/Rappel/settings.toml"));

        assert_eq!(path, PathBuf::from("/roaming/Rappel/rappel.log"));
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

        assert!(prepare_diagnostics_file(&blocker.join("settings.toml")).is_none());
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
