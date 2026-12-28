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
/// shadow, re-apply the DWM per-pixel alpha opt-in, disable DWM transitions
/// for the root window, and cloak the window from composition until the first
/// presented frame and placement are ready.
#[cfg(any(target_os = "windows", test))]
fn configure_splash_window(
    handle: Result<RawWindowHandle, raw_window_handle::HandleError>,
    disable_undecorated_shadow: impl FnOnce(),
    enable_transparent_background: impl FnOnce(isize) -> Result<(), i32>,
    disable_window_transitions: impl FnOnce(isize) -> Result<(), i32>,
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
    if let Err(code) = disable_window_transitions(hwnd) {
        tracing::error!(
            "could not disable window transitions: HRESULT 0x{:08X}",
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
const REVEAL_FALLBACK_PASSES: u8 = 6;

#[cfg(any(target_os = "windows", test))]
const PLACEMENT_TOLERANCE_POINTS: f32 = 1.0;

#[cfg(any(target_os = "windows", test))]
const PICKER_UNCLOAK_MAX_ATTEMPTS: u8 = 3;

#[cfg(any(target_os = "windows", test))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CloakPurpose {
    Splash,
    Picker,
}

/// The root window's cloak until its frame is presented and, when a placement
/// is pending, its placement has landed.
#[cfg(any(target_os = "windows", test))]
#[derive(Debug)]
struct CloakedRoot {
    hwnd: isize,
    purpose: CloakPurpose,
    logic_passes: u8,
    uncloak_failures: u8,
}

#[cfg(any(target_os = "windows", test))]
impl CloakedRoot {
    fn new(hwnd: isize, purpose: CloakPurpose) -> Self {
        Self {
            hwnd,
            purpose,
            logic_passes: 0,
            uncloak_failures: 0,
        }
    }

    /// Advances one logic pass. Returns the handle to reveal once the first
    /// frame has been painted and the requested placement has landed, when no
    /// placement remains to wait for, after the fallback wait, or on the next
    /// pass after a failed uncloak attempt.
    fn poll(
        &mut self,
        target: Option<egui::Pos2>,
        outer_rect: Option<egui::Rect>,
    ) -> Option<isize> {
        self.logic_passes = self.logic_passes.saturating_add(1);
        if self.logic_passes <= 1 {
            return None;
        }
        if self.uncloak_failures > 0 || cloak_should_reveal(self.logic_passes, target, outer_rect) {
            Some(self.hwnd)
        } else {
            None
        }
    }

    /// Records a failed reveal attempt and reports whether the pending state
    /// must now be cleared.
    fn record_uncloak_failure(&mut self) -> bool {
        self.uncloak_failures = self.uncloak_failures.saturating_add(1);
        match self.purpose {
            CloakPurpose::Splash => true,
            CloakPurpose::Picker => self.uncloak_failures >= PICKER_UNCLOAK_MAX_ATTEMPTS,
        }
    }
}

#[cfg(any(target_os = "windows", test))]
fn cloak_should_reveal(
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
    landed || logic_passes >= REVEAL_FALLBACK_PASSES
}

#[cfg(any(target_os = "windows", test))]
fn placement_landed(observed: egui::Pos2, target: egui::Pos2) -> bool {
    (observed.x - target.x).abs() <= PLACEMENT_TOLERANCE_POINTS
        && (observed.y - target.y).abs() <= PLACEMENT_TOLERANCE_POINTS
}

#[cfg(any(target_os = "windows", test))]
#[cfg_attr(not(target_os = "windows"), allow(dead_code))]
fn log_uncloak_failure(message: &str, code: i32) {
    tracing::error!("{message}: HRESULT 0x{:08X}", code as u32);
}

#[cfg(any(target_os = "windows", test))]
fn cancel_picker_cloak(pending: &mut Option<CloakedRoot>) -> Option<isize> {
    if pending
        .as_ref()
        .is_some_and(|cloak| cloak.purpose == CloakPurpose::Picker)
    {
        pending.take().map(|cloak| cloak.hwnd)
    } else {
        None
    }
}

#[cfg(any(target_os = "windows", test))]
fn should_arm_picker_cloak(root_visible: Option<bool>) -> bool {
    root_visible == Some(false)
}

/// The Windows summon focus: waits until the root window reports visible, then
/// makes exactly one native focus attempt.
#[cfg(any(target_os = "windows", test))]
#[derive(Debug, Default)]
struct PendingFocus {
    armed: bool,
}

#[cfg(any(target_os = "windows", test))]
impl PendingFocus {
    fn arm(&mut self) {
        self.armed = true;
    }

    fn clear(&mut self) {
        self.armed = false;
    }

    fn take_attempt(&mut self, root_visible: Option<bool>) -> bool {
        if self.armed && root_visible == Some(true) {
            self.armed = false;
            true
        } else {
            false
        }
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

/// The next Windows frame delay with a pending cloak: a pending picker cloak
/// keeps requesting immediate repaints until revealed or cancelled, while
/// other pending cloaks use the normal splash and hidden schedule.
#[cfg(any(target_os = "windows", test))]
fn scheduled_repaint_delay(
    pending_purpose: Option<CloakPurpose>,
    splash: Option<Duration>,
    exposure: WindowExposure,
) -> Option<Duration> {
    if pending_purpose == Some(CloakPurpose::Picker) {
        return Some(Duration::ZERO);
    }
    repaint_delay(splash, exposure)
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
    pending_cloak: Option<CloakedRoot>,
    #[cfg(target_os = "windows")]
    pending_focus: PendingFocus,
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
            pending_cloak: None,
            #[cfg(target_os = "windows")]
            pending_focus: PendingFocus::default(),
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
    fn flush_visibility(&mut self, ctx: &egui::Context) {
        while let Some(command) = self.shell.take_pending_visibility() {
            match command {
                VisibilityCommand::Summon => {
                    #[cfg(target_os = "windows")]
                    {
                        self.pending_focus.arm();
                        self.arm_picker_cloak(ctx);
                    }
                    #[cfg(not(target_os = "windows"))]
                    ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
                    self.native.summon();
                }
                VisibilityCommand::Hide => {
                    #[cfg(target_os = "windows")]
                    {
                        self.pending_focus.clear();
                        self.cancel_picker_cloak_for_hide();
                    }
                    self.native.hide();
                }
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

    #[cfg(target_os = "windows")]
    fn restore_picker_shadow(&mut self) {
        let requested = self.shell.take_pending_shadow_restore();
        restore_picker_shadow_once(requested, self.root_window.as_deref(), |window| {
            window.set_undecorated_shadow(true)
        });
    }

    #[cfg(target_os = "windows")]
    fn arm_picker_cloak(&mut self, ctx: &egui::Context) {
        let Some(window) = self.root_window.clone() else {
            tracing::error!("could not arm picker window cloak: root window unavailable");
            return;
        };
        if !should_arm_picker_cloak(window.is_visible()) {
            return;
        }
        self.cancel_pending_cloak();
        let hwnd = window
            .window_handle()
            .ok()
            .map(|handle| handle.as_raw())
            .and_then(win32_hwnd);
        let Some(hwnd) = hwnd else {
            tracing::error!("could not arm picker window cloak: missing Win32 HWND");
            return;
        };
        if let Err(code) = rappel_windows_shell::cloak_window(hwnd) {
            tracing::error!(
                "could not cloak picker window: HRESULT 0x{:08X}",
                code as u32
            );
            return;
        }
        self.pending_cloak = Some(CloakedRoot::new(hwnd, CloakPurpose::Picker));
        ctx.request_repaint_after(Duration::ZERO);
    }

    #[cfg(target_os = "windows")]
    fn cancel_pending_cloak(&mut self) {
        let Some(cloak) = self.pending_cloak.take() else {
            return;
        };
        if let Err(code) = rappel_windows_shell::uncloak_window(cloak.hwnd) {
            log_uncloak_failure("could not cancel pending window cloak", code);
        }
    }

    #[cfg(target_os = "windows")]
    fn cancel_picker_cloak_for_hide(&mut self) {
        if let Some(hwnd) = cancel_picker_cloak(&mut self.pending_cloak)
            && let Err(code) = rappel_windows_shell::uncloak_window(hwnd)
        {
            log_uncloak_failure("could not cancel picker window cloak", code);
        }
    }

    #[cfg(target_os = "windows")]
    fn attempt_pending_focus(&mut self) {
        let Some(window) = self.root_window.as_deref() else {
            return;
        };
        if !self.pending_focus.take_attempt(window.is_visible()) {
            return;
        }
        let hwnd = window
            .window_handle()
            .ok()
            .map(|handle| handle.as_raw())
            .and_then(win32_hwnd);
        let Some(hwnd) = hwnd else {
            tracing::error!("could not focus summoned window: missing Win32 HWND");
            return;
        };
        if let Err(code) = rappel_windows_shell::focus_window(hwnd) {
            tracing::error!(
                "could not focus summoned window: HRESULT 0x{:08X}",
                code as u32
            );
        }
    }

    #[cfg(target_os = "windows")]
    fn poll_pending_cloak(&mut self, ctx: &egui::Context) {
        let Some(state) = self.pending_cloak.as_mut() else {
            return;
        };
        let target = match state.purpose {
            CloakPurpose::Splash => self.shell.splash_placement_target(),
            CloakPurpose::Picker => self.shell.picker_placement_target(),
        };
        let outer_rect = ctx.input(|input| input.viewport().outer_rect);
        let Some(hwnd) = state.poll(target, outer_rect) else {
            return;
        };
        match rappel_windows_shell::uncloak_window(hwnd) {
            Ok(()) => self.pending_cloak = None,
            Err(code) => {
                let message = match state.purpose {
                    CloakPurpose::Splash => "could not reveal splash window",
                    CloakPurpose::Picker => "could not reveal picker window",
                };
                log_uncloak_failure(message, code);
                if state.record_uncloak_failure() {
                    self.pending_cloak = None;
                }
            }
        }
    }

    /// Schedules the next Windows frame: a pending picker cloak asks for
    /// immediate repaints, the splash timeline drives its fades and deadline,
    /// and a hidden window keeps polling so the global keybind is still
    /// checked.
    #[cfg(target_os = "windows")]
    fn schedule_repaint(&self, ctx: &egui::Context) {
        let exposure = if self.shell.is_hidden() {
            WindowExposure::Hidden
        } else {
            WindowExposure::Shown
        };
        let pending_purpose = self.pending_cloak.as_ref().map(|cloak| cloak.purpose);
        if let Some(delay) =
            scheduled_repaint_delay(pending_purpose, self.shell.splash_repaint_delay(), exposure)
        {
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
        self.attempt_pending_focus();
        #[cfg(target_os = "windows")]
        self.poll_pending_cloak(ctx);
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
        self.shell.flush_settings();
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
///
/// Only a fixed `&'static str` message is recorded. A message built at runtime
/// can quote clipboard content, as a failed string slice does, so it is
/// withheld and the location and backtrace identify the panic instead.
fn report_panic(info: &std::panic::PanicHookInfo<'_>) {
    let payload = info.payload();
    let message = if let Some(fixed) = payload.downcast_ref::<&'static str>() {
        *fixed
    } else if payload.is::<String>() {
        "panic message withheld"
    } else {
        "panic with a non-string payload"
    };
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
                    rappel_windows_shell::disable_window_transitions,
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
                app.pending_cloak =
                    cloaked_hwnd.map(|hwnd| CloakedRoot::new(hwnd, CloakPurpose::Splash));
                app.root_window = root_window;
                app
            };

            Ok(Box::new(app))
        }),
    )
}

#[cfg(test)]
mod tests;
