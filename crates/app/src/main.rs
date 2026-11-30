//! Composition root: load policy from the core, wire both adapters, run the UI.

#![cfg_attr(
    not(any(test, debug_assertions, feature = "dev-console")),
    windows_subsystem = "windows"
)]

use std::fs::{self, OpenOptions};
use std::path::{Path, PathBuf};
#[cfg(target_os = "windows")]
use std::time::Duration;
use std::time::Instant;

use eframe::egui;
use rappel_core::{History, MIN_WINDOW_HEIGHT, MIN_WINDOW_WIDTH, SettingsStore};
use rappel_ui_shell::UiShell;

#[cfg(target_os = "windows")]
use rappel_windows_shell::{ClipboardWriteRequest, WakeSignal, WindowsShell, clock_since};
#[cfg(target_os = "windows")]
use std::sync::Arc;

/// The OS window-deactivation edge, read from this frame's events rather than
/// from a focused level flag.
#[cfg(any(target_os = "windows", test))]
fn focus_lost(events: &[egui::Event]) -> bool {
    events
        .iter()
        .any(|event| matches!(event, egui::Event::WindowFocused(false)))
}

struct App {
    shell: UiShell,
    #[cfg(target_os = "windows")]
    windows: WindowsShell,
    #[cfg(target_os = "windows")]
    hidden: bool,
}

impl App {
    /// Moves OS events into core state. The OS side stays here; the decisions
    /// live in the core and in [`UiShell`].
    #[cfg(target_os = "windows")]
    fn drain_os_events(&mut self, ctx: &egui::Context) {
        if self.windows.try_take_keybind() {
            if self.hidden {
                self.shell.keybind_pressed(ctx);
                self.hidden = false;
            } else {
                self.shell.keybind_pressed_while_open(ctx);
            }
        }
        while let Some(capture) = self.windows.try_take_capture() {
            self.shell.accept_capture(capture.into());
        }
    }

    #[cfg(target_os = "windows")]
    fn flush_writes(&mut self) {
        while let Some(write) = self.shell.take_pending_write() {
            let request = ClipboardWriteRequest::new(write.text, write.kind);
            if let Err(error) = self.windows.write(request) {
                tracing::error!("clipboard write failed: {error}");
            }
        }
    }

    #[cfg(target_os = "windows")]
    fn flush_keybind_changes(&mut self) {
        while let Some(change) = self.shell.take_keybind_change() {
            let registration = self
                .windows
                .rebind_keybind(&change.previous, &change.current);
            self.shell.report_keybind_registration(registration);
        }
    }

    /// Hands shell-staged commands to the adapters. Called after both `logic`
    /// and `ui` so a selection made on the frame the window hides still writes.
    #[cfg(target_os = "windows")]
    fn flush_shell_commands(&mut self) {
        self.flush_writes();
        self.flush_keybind_changes();
    }
}

impl eframe::App for App {
    fn logic(&mut self, ctx: &egui::Context, frame: &mut eframe::Frame) {
        // Draining the repaint channel is what turns a foreign-thread capture
        // into a fresh frame; do that before polling the adapters for this one.
        self.shell.logic(ctx, frame);
        #[cfg(target_os = "windows")]
        {
            // The pre-keybind `hidden` value discards focus events left over
            // from Rappel's own hide/show; only a fresh deactivation counts.
            if !self.hidden && ctx.input(|input| focus_lost(&input.events)) {
                self.shell.hide_window(ctx);
            }
            self.drain_os_events(ctx);
            if self.shell.take_hidden_request() {
                self.hidden = true;
            }
            if self.hidden {
                // Hidden windows are painted at a throttled rate; keep asking
                // for frames so the global keybind is still polled.
                ctx.request_repaint_after(Duration::from_millis(100));
            }
            self.flush_shell_commands();
        }
    }

    fn ui(&mut self, ui: &mut egui::Ui, frame: &mut eframe::Frame) {
        self.shell.ui(ui, frame);
        #[cfg(target_os = "windows")]
        self.flush_shell_commands();
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        #[cfg(target_os = "windows")]
        self.windows.shutdown();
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
    let settings = store.as_ref().map(SettingsStore::load).unwrap_or_default();

    let viewport = egui::ViewportBuilder::default()
        .with_title("Rappel")
        .with_inner_size([settings.window_width as f32, settings.window_height as f32])
        .with_min_inner_size([MIN_WINDOW_WIDTH as f32, MIN_WINDOW_HEIGHT as f32]);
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

            let origin = Instant::now();
            let shell = match store {
                Some(store) => UiShell::with_store(History::new(), settings.clone(), store, origin),
                None => UiShell::with_origin(History::new(), settings.clone(), origin),
            };

            #[cfg(target_os = "windows")]
            {
                let mut shell = shell;
                let mut windows = WindowsShell::new(settings.clone(), clock_since(origin));
                let signal = shell.repaint_signal();
                let wake: WakeSignal = Arc::new(move || signal.notify());
                if let Err(error) = windows.start(wake) {
                    tracing::error!("clipboard monitor did not start: {error}");
                }
                let registration = windows.start_keybind(&settings.keybind);
                shell.report_keybind_registration(registration);

                Ok(Box::new(App {
                    shell,
                    windows,
                    hidden: false,
                }))
            }
            #[cfg(not(target_os = "windows"))]
            {
                Ok(Box::new(App { shell }))
            }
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
