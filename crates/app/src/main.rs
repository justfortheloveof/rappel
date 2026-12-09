//! Composition root: load policy from the core, wire both adapters, run the UI.

#![cfg_attr(
    not(any(test, debug_assertions, feature = "dev-console")),
    windows_subsystem = "windows"
)]

use std::fs::{self, OpenOptions};
use std::path::Path;
use std::sync::Arc;
#[cfg(target_os = "windows")]
use std::time::Duration;
#[cfg(target_os = "linux")]
use std::time::{Duration, Instant};

use eframe::egui;
use rappel_core::{SettingsKeeper, SettingsStore, WINDOW_HEIGHT_RANGE, WINDOW_WIDTH_RANGE};
use rappel_ui_shell::{FrameEvents, UiShell, VisibilityCommand};

#[cfg(target_os = "linux")]
use rappel_linux_shell::{LinuxShell, WakeSignal};
#[cfg(target_os = "windows")]
use rappel_windows_shell::{WakeSignal, WindowsShell};

#[cfg(target_os = "windows")]
mod tray;

mod paths;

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

/// How long the post-summon focus-churn guard runs on Linux: the window of
/// focus-loss edges deferred after an executed summon, until each is verified
/// against the compositor.
///
/// The summon's own move onto the active workspace churns focus for a few
/// milliseconds. A live capture measured the compositor's `movewindow` at
/// +0 ms, the window becoming active at +4 ms, and a spurious
/// `Focused(false)` edge arriving at +3 ms — the app judged shown plus
/// focus lost and hid its own fresh summon. The guard defers edges for
/// 500 ms, about 100 times the measured churn window, and each deferred edge
/// is verified by a background confirmation instead of being dropped blind:
/// the churn is still dropped, but a genuine away-click inside the window now
/// hides about 50 ms after the click instead of waiting for Escape or a
/// workspace switch.
#[cfg(target_os = "linux")]
const SUMMON_CHURN_GUARD: Duration = Duration::from_millis(500);

/// The deadline an executed summon arms the post-summon churn guard with.
#[cfg(target_os = "linux")]
fn summon_churn_guard_deadline(now: Instant) -> Option<Instant> {
    Some(now + SUMMON_CHURN_GUARD)
}

/// Whether the post-summon churn guard is active at `now`: armed by an
/// executed summon, active only strictly before its deadline, and expiring on
/// its own — the timestamps are compared, no timer is needed.
#[cfg(target_os = "linux")]
fn churn_guard_is_active(guard_until: Option<Instant>, now: Instant) -> bool {
    match guard_until {
        Some(until) => now < until,
        None => false,
    }
}

/// What this frame does with a focus-loss edge, judged against the churn
/// guard and the confirmation state.
#[cfg(target_os = "linux")]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum FocusEdgeAction {
    /// No action: the frame's focus-loss output stands on its own.
    None,
    /// The edge is deferred: start the background confirmation of it.
    ConfirmFocusLoss,
}

/// Judges this frame's focus-loss edge against the post-summon churn guard,
/// replacing the blind drop with a ground-truth verification:
///
/// - A verdict taken from a confirmation is a genuine loss: report the edge so
///   the hide proceeds, inside or after the guard.
/// - An edge inside the guard is deferred (reported false): its churn or
///   genuineness is unknown until the confirmation queries the compositor.
///   With no confirmation in flight the frame starts one; further edges
///   coalesce into the running query, which judges the window's current state.
/// - An edge outside the guard passes through unchanged — today's behavior.
#[cfg(target_os = "linux")]
fn judge_focus_edge(
    edge: bool,
    guard_active: bool,
    pending_in_flight: bool,
    confirmed: bool,
) -> (bool, FocusEdgeAction) {
    if confirmed {
        return (true, FocusEdgeAction::None);
    }
    if edge && guard_active {
        return (
            false,
            if pending_in_flight {
                FocusEdgeAction::None
            } else {
                FocusEdgeAction::ConfirmFocusLoss
            },
        );
    }
    (edge, FocusEdgeAction::None)
}

struct App {
    shell: UiShell,
    native: NativeShell,
    // The deadline of the post-summon focus-churn guard, armed by an
    // executed summon and compared against each frame's clock; `None` while
    // no guard is armed. Focus-loss edges judged while it is active are
    // deferred and verified, not dropped. `SUMMON_CHURN_GUARD` documents the
    // measured churn.
    #[cfg(target_os = "linux")]
    summon_churn_guard_until: Option<Instant>,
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

    /// Linux forwards the net intent to the shell. An executed summon arms
    /// the post-summon churn guard, so the focus loss the summon's own move
    /// produces is deferred and verified as churn instead of hiding the fresh
    /// summon.
    #[cfg(target_os = "linux")]
    fn apply_visibility(&mut self, command: VisibilityCommand) {
        match command {
            VisibilityCommand::Summon => {
                self.summon_churn_guard_until = summon_churn_guard_deadline(Instant::now());
                self.native.summon();
            }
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
        // The focus event is real egui input on every platform. On Linux the
        // edge first passes the post-summon churn guard: an edge inside the
        // guard is deferred and verified by a background confirmation instead
        // of being dropped blind, and a confirmed verdict is reported as a
        // genuine loss so the hide proceeds.
        #[cfg(target_os = "linux")]
        let (focus_lost, focus_edge_action) = {
            let edge = ctx.input(|input| focus_lost(&input.events));
            let confirmed = self.native.try_take_confirmed_focus_lost();
            let pending = self.native.focus_confirmation_pending();
            judge_focus_edge(
                edge,
                churn_guard_is_active(self.summon_churn_guard_until, Instant::now()),
                pending,
                confirmed,
            )
        };
        #[cfg(target_os = "linux")]
        if focus_edge_action == FocusEdgeAction::ConfirmFocusLoss {
            self.native.confirm_focus_loss();
        }
        #[cfg(target_os = "windows")]
        let focus_lost = ctx.input(|input| focus_lost(&input.events));
        self.shell.logic(
            ctx,
            FrameEvents {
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
                #[cfg(target_os = "linux")]
                summon_churn_guard_until: None,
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
    #[cfg(target_os = "linux")]
    use std::time::{Duration, Instant};

    use eframe::egui::{Event, pos2};

    use super::paths::DIAGNOSTICS_FILE;
    #[cfg(target_os = "linux")]
    use super::{
        FocusEdgeAction, SUMMON_CHURN_GUARD, churn_guard_is_active, judge_focus_edge,
        summon_churn_guard_deadline,
    };
    use super::{focus_lost, install_panic_hook, open_diagnostics_subscriber};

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

    #[cfg(target_os = "linux")]
    #[test]
    fn a_summon_arms_a_churn_guard_deadline() {
        let now = Instant::now();

        let deadline = summon_churn_guard_deadline(now);

        assert_eq!(deadline, Some(now + SUMMON_CHURN_GUARD));
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn the_churn_guard_is_active_only_strictly_before_its_deadline() {
        let now = Instant::now();

        // No guard armed, and a guard that has expired: both inactive.
        assert!(!churn_guard_is_active(None, now));
        assert!(!churn_guard_is_active(
            Some(now - Duration::from_millis(1)),
            now
        ));
        // Active strictly before the deadline: the deadline instant itself,
        // and anything after it, is outside the guard.
        assert!(churn_guard_is_active(
            Some(now + Duration::from_millis(1)),
            now
        ));
        assert!(!churn_guard_is_active(Some(now), now));
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn an_edge_inside_the_guard_without_a_confirmation_in_flight_defers_and_starts_one() {
        // The edge is not judged yet — its churn or genuineness is unknown
        // until the confirmation queries the compositor — so it is deferred
        // and the frame starts the confirmation.
        let (focus_lost, action) = judge_focus_edge(true, true, false, false);

        assert!(!focus_lost);
        assert_eq!(action, FocusEdgeAction::ConfirmFocusLoss);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn an_edge_inside_the_guard_with_a_confirmation_in_flight_defers_without_starting_another() {
        // The deferred edges coalesce into the running query: starting a
        // second confirmation would only re-ask the same question.
        let (focus_lost, action) = judge_focus_edge(true, true, true, false);

        assert!(!focus_lost);
        assert_eq!(action, FocusEdgeAction::None);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn a_confirmed_loss_is_reported_so_the_hide_proceeds() {
        // The verdict of a deferred edge outranks everything: it is reported
        // on the frame that takes it, with or without a fresh edge, inside
        // or after the guard — the hide runs through the unchanged state
        // machine.
        for (edge, guard_active) in [(true, true), (false, true), (true, false), (false, false)] {
            let (focus_lost, action) = judge_focus_edge(edge, guard_active, false, true);

            assert!(focus_lost, "edge={edge} guard_active={guard_active}");
            assert_eq!(action, FocusEdgeAction::None);
        }
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn an_edge_outside_the_guard_passes_through_unchanged() {
        // No guard armed, or the guard expired: today's behavior — the edge
        // reaches the state machine unverified.
        for (edge, guard_active) in [(true, false), (false, false)] {
            let (focus_lost, action) = judge_focus_edge(edge, guard_active, false, false);

            assert_eq!(focus_lost, edge, "guard_active={guard_active}");
            assert_eq!(action, FocusEdgeAction::None);
        }
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn a_quiet_frame_passes_through_unchanged_inside_and_outside_the_guard() {
        // A frame without an edge has nothing to verify or defer, inside the
        // guard or outside it.
        for guard_active in [true, false] {
            let (focus_lost, action) = judge_focus_edge(false, guard_active, false, false);

            assert!(!focus_lost, "guard_active={guard_active}");
            assert_eq!(action, FocusEdgeAction::None);
        }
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
