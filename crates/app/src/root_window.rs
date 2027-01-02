//! Windows root-window policy: splash setup, cloak/reveal, focus, repaint,
//! and clear colour behind a narrow window port.

use std::time::Duration;

use eframe::egui;
use rappel_ui_shell::VisibilityCommand;

/// A resolved Win32 window handle.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct WindowHandle(isize);

impl WindowHandle {
    pub(crate) const fn from_raw(raw: isize) -> Self {
        Self(raw)
    }
}

/// A physical-pixel position reported by the OS windowing layer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct PhysicalPoint {
    pub x: i32,
    pub y: i32,
}

pub(crate) trait WindowPort {
    /// None when no root window exists; Some(is_visible()) otherwise.
    fn visibility(&self) -> Option<bool>;
    /// None when the root window or its Win32 handle is unavailable/non-Win32.
    fn hwnd(&self) -> Option<WindowHandle>;
    /// Physical outer top-left; None when unavailable or the query fails.
    fn outer_position_physical(&self) -> Option<PhysicalPoint>;
    /// Caller guarantees visibility().is_some() before calling.
    fn set_undecorated_shadow(&self, enabled: bool);
    fn enable_transparent_background(&self, hwnd: WindowHandle) -> Result<(), i32>;
    fn disable_window_transitions(&self, hwnd: WindowHandle) -> Result<(), i32>;
    fn cloak_window(&self, hwnd: WindowHandle) -> Result<(), i32>;
    fn uncloak_window(&self, hwnd: WindowHandle) -> Result<(), i32>;
    fn focus_window(&self, hwnd: WindowHandle) -> Result<(), i32>;
}

#[cfg(target_os = "windows")]
use std::sync::Arc;

#[cfg(any(target_os = "windows", test))]
use raw_window_handle::RawWindowHandle;
#[cfg(target_os = "windows")]
use winit::platform::windows::WindowExtWindows as _;

#[cfg(any(target_os = "windows", test))]
fn win32_hwnd(handle: RawWindowHandle) -> Option<isize> {
    match handle {
        RawWindowHandle::Win32(handle) => Some(handle.hwnd.get()),
        _ => None,
    }
}

#[cfg(any(target_os = "windows", test))]
fn resolve_hwnd(
    window_present: bool,
    handle: Result<RawWindowHandle, raw_window_handle::HandleError>,
) -> Option<WindowHandle> {
    if !window_present {
        return None;
    }
    handle.ok().and_then(win32_hwnd).map(WindowHandle::from_raw)
}

/// Production window port wrapping the stored winit root window and its
/// resolved Win32 handle.
#[cfg(target_os = "windows")]
#[cfg_attr(test, allow(dead_code))]
pub(crate) struct WindowsWindowPort {
    window: Option<Arc<winit::window::Window>>,
    hwnd: Option<WindowHandle>,
}

#[cfg(target_os = "windows")]
#[cfg_attr(test, allow(dead_code))]
impl WindowsWindowPort {
    pub(crate) fn new(
        window: Option<Arc<winit::window::Window>>,
        handle: Result<RawWindowHandle, raw_window_handle::HandleError>,
    ) -> Self {
        let hwnd = resolve_hwnd(window.is_some(), handle);
        Self { window, hwnd }
    }
}

#[cfg(target_os = "windows")]
#[cfg_attr(test, allow(dead_code))]
impl WindowPort for WindowsWindowPort {
    fn visibility(&self) -> Option<bool> {
        self.window.as_ref().map(|window| {
            // winit's Windows backend always reports Some(IsWindowVisible).
            window.is_visible().unwrap_or(false)
        })
    }

    fn hwnd(&self) -> Option<WindowHandle> {
        self.hwnd
    }

    fn outer_position_physical(&self) -> Option<PhysicalPoint> {
        self.window
            .as_ref()
            .and_then(|window| window.outer_position().ok())
            .map(|position| PhysicalPoint {
                x: position.x,
                y: position.y,
            })
    }

    fn set_undecorated_shadow(&self, enabled: bool) {
        if let Some(window) = &self.window {
            window.set_undecorated_shadow(enabled);
        }
    }

    fn enable_transparent_background(&self, hwnd: WindowHandle) -> Result<(), i32> {
        rappel_windows_shell::enable_transparent_background(hwnd.0)
    }

    fn disable_window_transitions(&self, hwnd: WindowHandle) -> Result<(), i32> {
        rappel_windows_shell::disable_window_transitions(hwnd.0)
    }

    fn cloak_window(&self, hwnd: WindowHandle) -> Result<(), i32> {
        rappel_windows_shell::cloak_window(hwnd.0)
    }

    fn uncloak_window(&self, hwnd: WindowHandle) -> Result<(), i32> {
        rappel_windows_shell::uncloak_window(hwnd.0)
    }

    fn focus_window(&self, hwnd: WindowHandle) -> Result<(), i32> {
        rappel_windows_shell::focus_window(hwnd.0)
    }
}

const SPLASH_SIZE: [f32; 2] = rappel_ui_shell::Logo::logical_size();

/// The Windows root starts as the transparent, non-activating splash viewport
/// and is reconfigured in place once hidden, never recreated.
pub(crate) fn splash_viewport() -> egui::ViewportBuilder {
    super::base_viewport()
        .with_transparent(true)
        .with_inner_size(SPLASH_SIZE)
        .with_active(false)
        .with_window_level(egui::WindowLevel::AlwaysOnTop)
}

const REVEAL_FALLBACK_PASSES: u8 = 6;

const PLACEMENT_TOLERANCE_PIXELS: f64 = 1.0;

const PICKER_UNCLOAK_MAX_ATTEMPTS: u8 = 3;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CloakPurpose {
    Splash,
    Picker,
}

/// The root window's cloak until its frame is presented and, when a placement
/// is pending, its placement has landed.
#[derive(Debug)]
struct CloakedRoot {
    hwnd: WindowHandle,
    purpose: CloakPurpose,
    logic_passes: u8,
    uncloak_failures: u8,
}

#[derive(Debug)]
struct DeferredCancel {
    hwnd: WindowHandle,
    purpose: CloakPurpose,
}

impl CloakedRoot {
    fn new(hwnd: WindowHandle, purpose: CloakPurpose) -> Self {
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
        target: Option<rappel_core::Point>,
        observed: Option<PhysicalPoint>,
    ) -> Option<WindowHandle> {
        self.logic_passes = self.logic_passes.saturating_add(1);
        if self.logic_passes <= 1 {
            return None;
        }
        if self.uncloak_failures > 0 || cloak_should_reveal(self.logic_passes, target, observed) {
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

fn cloak_should_reveal(
    logic_passes: u8,
    target: Option<rappel_core::Point>,
    observed: Option<PhysicalPoint>,
) -> bool {
    let Some(target) = target else {
        return true;
    };
    let landed = observed.is_some_and(|observed| placement_landed(observed, target));
    landed || logic_passes >= REVEAL_FALLBACK_PASSES
}

fn placement_landed(observed: PhysicalPoint, target: rappel_core::Point) -> bool {
    (f64::from(observed.x) - target.x).abs() <= PLACEMENT_TOLERANCE_PIXELS
        && (f64::from(observed.y) - target.y).abs() <= PLACEMENT_TOLERANCE_PIXELS
}

fn log_hresult_failure(message: &str, code: i32) {
    tracing::error!("{message}: HRESULT 0x{:08X}", code as u32);
}

/// The Windows summon focus: waits until the root window reports visible, then
/// makes exactly one native focus attempt.
#[derive(Debug, Default)]
struct PendingFocus {
    armed: bool,
}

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

const TRANSPARENT_CLEAR_COLOR: [f32; 4] = [0.0, 0.0, 0.0, 0.0];

/// The opaque picker clear: the panel fill's RGB with full alpha.
fn picker_clear_color(visuals: &egui::Visuals) -> [f32; 4] {
    let [red, green, blue, _alpha] = visuals.panel_fill.to_normalized_gamma_f32();
    [red, green, blue, 1.0]
}

const HIDDEN_REPAINT_INTERVAL: Duration = Duration::from_millis(100);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum WindowExposure {
    Shown,
    Hidden,
}

/// The next Windows frame delay: an active splash timeline wins; otherwise a
/// hidden window keeps polling at the throttled rate so the global keybind is
/// still polled.
fn repaint_delay(splash: Option<Duration>, exposure: WindowExposure) -> Option<Duration> {
    splash.or(match exposure {
        WindowExposure::Hidden => Some(HIDDEN_REPAINT_INTERVAL),
        WindowExposure::Shown => None,
    })
}

/// The next Windows frame delay with a pending cloak: a pending picker cloak
/// keeps requesting immediate repaints until revealed or cancelled, while
/// other pending cloaks use the normal splash and hidden schedule.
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

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct RootWindowEffects {
    pub repaint_after: Option<Duration>,
}

pub(crate) struct LogicPassInput {
    pub splash_target: Option<rappel_core::Point>,
    pub picker_target: Option<rappel_core::Point>,
    pub splash_repaint_delay: Option<Duration>,
    pub exposure: WindowExposure,
}

pub(crate) struct UiPassInput {
    pub splash_repaint_delay: Option<Duration>,
    pub exposure: WindowExposure,
}

pub(crate) struct RootWindow<P: WindowPort> {
    port: P,
    pending_cloak: Option<CloakedRoot>,
    deferred_cancel: Option<DeferredCancel>,
    pending_focus: PendingFocus,
}

impl<P: WindowPort> RootWindow<P> {
    pub(crate) fn new(port: P) -> Self {
        let mut root = Self {
            port,
            pending_cloak: None,
            deferred_cancel: None,
            pending_focus: PendingFocus::default(),
        };
        root.configure_startup();
        root
    }

    fn configure_startup(&mut self) {
        if self.port.visibility().is_none() {
            return;
        }
        self.port.set_undecorated_shadow(false);
        let Some(hwnd) = self.port.hwnd() else {
            return;
        };
        if let Err(code) = self.port.enable_transparent_background(hwnd) {
            log_hresult_failure("could not enable transparent window background", code);
        }
        if let Err(code) = self.port.disable_window_transitions(hwnd) {
            log_hresult_failure("could not disable window transitions", code);
        }
        match self.port.cloak_window(hwnd) {
            Ok(()) => {
                self.pending_cloak = Some(CloakedRoot::new(hwnd, CloakPurpose::Splash));
            }
            Err(code) => log_hresult_failure("could not cloak splash window", code),
        }
    }

    pub(crate) fn restore_picker_shadow(&mut self, requested: bool) {
        if !requested {
            return;
        }
        if self.port.visibility().is_none() {
            tracing::error!("could not restore picker window shadow: root window unavailable");
            return;
        }
        self.port.set_undecorated_shadow(true);
    }

    pub(crate) fn visibility_command(&mut self, command: VisibilityCommand) -> RootWindowEffects {
        match command {
            VisibilityCommand::Summon => {
                self.pending_focus.arm();
                match self.port.visibility() {
                    None => {
                        tracing::error!(
                            "could not arm picker window cloak: root window unavailable"
                        );
                        return RootWindowEffects::default();
                    }
                    Some(false) => {}
                    Some(true) => return RootWindowEffects::default(),
                }
                self.resolve_deferred_cancel();
                self.cancel_pending_cloak();
                let Some(hwnd) = self.port.hwnd() else {
                    tracing::error!("could not arm picker window cloak: missing Win32 HWND");
                    return RootWindowEffects::default();
                };
                if let Err(code) = self.port.cloak_window(hwnd) {
                    log_hresult_failure("could not cloak picker window", code);
                    return RootWindowEffects::default();
                }
                self.pending_cloak = Some(CloakedRoot::new(hwnd, CloakPurpose::Picker));
                RootWindowEffects {
                    repaint_after: Some(Duration::ZERO),
                }
            }
            VisibilityCommand::Hide => {
                self.pending_focus.clear();
                if let Some(cloak) = self.pending_cloak.take() {
                    self.deferred_cancel = Some(DeferredCancel {
                        hwnd: cloak.hwnd,
                        purpose: cloak.purpose,
                    });
                }
                RootWindowEffects::default()
            }
        }
    }

    fn cancel_pending_cloak(&mut self) {
        let Some(cloak) = self.pending_cloak.take() else {
            return;
        };
        if let Err(code) = self.port.uncloak_window(cloak.hwnd) {
            log_hresult_failure("could not cancel pending window cloak", code);
        }
    }

    fn resolve_deferred_cancel(&mut self) {
        let Some(deferred) = self.deferred_cancel.take() else {
            return;
        };
        if let Err(code) = self.port.uncloak_window(deferred.hwnd) {
            let message = match deferred.purpose {
                CloakPurpose::Picker => "could not cancel picker window cloak",
                CloakPurpose::Splash => "could not cancel splash window cloak",
            };
            log_hresult_failure(message, code);
        }
    }

    fn attempt_pending_focus(&mut self) {
        let Some(visible) = self.port.visibility() else {
            return;
        };
        if !self.pending_focus.take_attempt(Some(visible)) {
            return;
        }
        let Some(hwnd) = self.port.hwnd() else {
            tracing::error!("could not focus summoned window: missing Win32 HWND");
            return;
        };
        if let Err(code) = self.port.focus_window(hwnd) {
            log_hresult_failure("could not focus summoned window", code);
        }
    }

    fn poll_pending_cloak(&mut self, input: &LogicPassInput) {
        let Some(state) = self.pending_cloak.as_mut() else {
            return;
        };
        let target = match state.purpose {
            CloakPurpose::Splash => input.splash_target,
            CloakPurpose::Picker => input.picker_target,
        };
        let observed = self.port.outer_position_physical();
        let Some(hwnd) = state.poll(target, observed) else {
            return;
        };
        let purpose = state.purpose;
        match self.port.uncloak_window(hwnd) {
            Ok(()) => self.pending_cloak = None,
            Err(code) => {
                let message = match purpose {
                    CloakPurpose::Splash => "could not reveal splash window",
                    CloakPurpose::Picker => "could not reveal picker window",
                };
                log_hresult_failure(message, code);
                let clear = self
                    .pending_cloak
                    .as_mut()
                    .is_some_and(CloakedRoot::record_uncloak_failure);
                if clear {
                    self.pending_cloak = None;
                }
            }
        }
    }

    fn schedule_repaint(
        &self,
        splash_repaint_delay: Option<Duration>,
        exposure: WindowExposure,
    ) -> Option<Duration> {
        let pending_purpose = self.pending_cloak.as_ref().map(|cloak| cloak.purpose);
        scheduled_repaint_delay(pending_purpose, splash_repaint_delay, exposure)
    }

    pub(crate) fn logic_pass(&mut self, input: LogicPassInput) -> RootWindowEffects {
        if self.port.visibility() == Some(false) {
            self.resolve_deferred_cancel();
        }
        self.attempt_pending_focus();
        self.poll_pending_cloak(&input);
        RootWindowEffects {
            repaint_after: self.schedule_repaint(input.splash_repaint_delay, input.exposure),
        }
    }

    pub(crate) fn ui_pass(&mut self, input: UiPassInput) -> RootWindowEffects {
        RootWindowEffects {
            repaint_after: self.schedule_repaint(input.splash_repaint_delay, input.exposure),
        }
    }

    pub(crate) fn clear_color(&self, transparent_clear: bool, visuals: &egui::Visuals) -> [f32; 4] {
        if transparent_clear {
            TRANSPARENT_CLEAR_COLOR
        } else {
            picker_clear_color(visuals)
        }
    }
}

#[cfg(test)]
pub(crate) mod fake {
    use std::cell::RefCell;
    use std::collections::VecDeque;
    use std::rc::Rc;

    use super::{PhysicalPoint, WindowHandle, WindowPort};

    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub(crate) enum WindowCall {
        SetUndecoratedShadow(bool),
        EnableTransparentBackground(WindowHandle),
        DisableWindowTransitions(WindowHandle),
        Cloak(WindowHandle),
        Uncloak(WindowHandle),
        Focus(WindowHandle),
    }

    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub(crate) enum WindowOp {
        EnableTransparentBackground,
        DisableWindowTransitions,
        Cloak,
        Uncloak,
        Focus,
    }

    #[derive(Default)]
    struct FakeFailures {
        enable_transparent_background: VecDeque<i32>,
        disable_window_transitions: VecDeque<i32>,
        cloak: VecDeque<i32>,
        uncloak: VecDeque<i32>,
        focus: VecDeque<i32>,
    }

    impl FakeFailures {
        fn queue_for(&mut self, op: WindowOp) -> &mut VecDeque<i32> {
            match op {
                WindowOp::EnableTransparentBackground => &mut self.enable_transparent_background,
                WindowOp::DisableWindowTransitions => &mut self.disable_window_transitions,
                WindowOp::Cloak => &mut self.cloak,
                WindowOp::Uncloak => &mut self.uncloak,
                WindowOp::Focus => &mut self.focus,
            }
        }
    }

    #[derive(Default)]
    struct FakeWindowState {
        visibility: Option<bool>,
        hwnd: Option<WindowHandle>,
        outer_position: Option<PhysicalPoint>,
        failures: FakeFailures,
        calls: Vec<WindowCall>,
    }

    #[derive(Clone, Default)]
    pub(crate) struct FakeWindowPort {
        state: Rc<RefCell<FakeWindowState>>,
    }

    impl FakeWindowPort {
        pub(crate) fn new() -> Self {
            Self::default()
        }

        pub(crate) fn set_visibility(&self, visibility: Option<bool>) {
            self.state.borrow_mut().visibility = visibility;
        }

        pub(crate) fn set_hwnd(&self, hwnd: Option<WindowHandle>) {
            self.state.borrow_mut().hwnd = hwnd;
        }

        pub(crate) fn set_outer_position(&self, position: Option<PhysicalPoint>) {
            self.state.borrow_mut().outer_position = position;
        }

        pub(crate) fn fail_next(&self, op: WindowOp, code: i32) {
            self.state
                .borrow_mut()
                .failures
                .queue_for(op)
                .push_back(code);
        }

        pub(crate) fn calls(&self) -> Vec<WindowCall> {
            self.state.borrow().calls.clone()
        }

        pub(crate) fn clear_calls(&self) {
            self.state.borrow_mut().calls.clear();
        }

        fn record(&self, call: WindowCall, op: WindowOp) -> Result<(), i32> {
            let mut state = self.state.borrow_mut();
            state.calls.push(call);
            match state.failures.queue_for(op).pop_front() {
                Some(code) => Err(code),
                None => Ok(()),
            }
        }
    }

    impl WindowPort for FakeWindowPort {
        fn visibility(&self) -> Option<bool> {
            self.state.borrow().visibility
        }

        fn hwnd(&self) -> Option<WindowHandle> {
            self.state.borrow().hwnd
        }

        fn outer_position_physical(&self) -> Option<PhysicalPoint> {
            self.state.borrow().outer_position
        }

        fn set_undecorated_shadow(&self, enabled: bool) {
            self.state
                .borrow_mut()
                .calls
                .push(WindowCall::SetUndecoratedShadow(enabled));
        }

        fn enable_transparent_background(&self, hwnd: WindowHandle) -> Result<(), i32> {
            self.record(
                WindowCall::EnableTransparentBackground(hwnd),
                WindowOp::EnableTransparentBackground,
            )
        }

        fn disable_window_transitions(&self, hwnd: WindowHandle) -> Result<(), i32> {
            self.record(
                WindowCall::DisableWindowTransitions(hwnd),
                WindowOp::DisableWindowTransitions,
            )
        }

        fn cloak_window(&self, hwnd: WindowHandle) -> Result<(), i32> {
            self.record(WindowCall::Cloak(hwnd), WindowOp::Cloak)
        }

        fn uncloak_window(&self, hwnd: WindowHandle) -> Result<(), i32> {
            self.record(WindowCall::Uncloak(hwnd), WindowOp::Uncloak)
        }

        fn focus_window(&self, hwnd: WindowHandle) -> Result<(), i32> {
            self.record(WindowCall::Focus(hwnd), WindowOp::Focus)
        }
    }
}

#[cfg(test)]
pub(crate) use fake::{FakeWindowPort, WindowCall, WindowOp};

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::Path;
    use std::time::Duration;

    use eframe::egui;

    use super::*;
    use crate::diagnostics_fixture::{TempDir, diagnostics_writer};

    const E_FAIL: i32 = -2147467259;

    const ROOT_HWND: WindowHandle = WindowHandle::from_raw(0x1234);
    const PICKER_HWND: WindowHandle = WindowHandle::from_raw(0x5678);
    const REARMED_HWND: WindowHandle = WindowHandle::from_raw(0x9abc);

    fn started_root(
        visibility: Option<bool>,
        hwnd: Option<WindowHandle>,
    ) -> (FakeWindowPort, RootWindow<FakeWindowPort>) {
        let fake = FakeWindowPort::new();
        fake.set_visibility(visibility);
        fake.set_hwnd(hwnd);
        let root = RootWindow::new(fake.clone());
        (fake, root)
    }

    fn splash_root() -> (FakeWindowPort, RootWindow<FakeWindowPort>) {
        let fake = FakeWindowPort::new();
        fake.set_visibility(Some(false));
        fake.set_hwnd(Some(ROOT_HWND));
        let root = RootWindow::new(fake.clone());
        assert_eq!(
            fake.calls(),
            vec![
                WindowCall::SetUndecoratedShadow(false),
                WindowCall::EnableTransparentBackground(ROOT_HWND),
                WindowCall::DisableWindowTransitions(ROOT_HWND),
                WindowCall::Cloak(ROOT_HWND),
            ]
        );
        fake.clear_calls();
        (fake, root)
    }

    fn picker_root() -> (FakeWindowPort, RootWindow<FakeWindowPort>) {
        let fake = FakeWindowPort::new();
        let mut root = RootWindow::new(fake.clone());
        fake.set_visibility(Some(false));
        fake.set_hwnd(Some(PICKER_HWND));
        let effects = root.visibility_command(VisibilityCommand::Summon);
        assert_eq!(effects.repaint_after, Some(Duration::ZERO));
        assert_eq!(fake.calls(), vec![WindowCall::Cloak(PICKER_HWND)]);
        fake.clear_calls();
        (fake, root)
    }

    fn logic_input(
        splash_target: Option<rappel_core::Point>,
        picker_target: Option<rappel_core::Point>,
        exposure: WindowExposure,
    ) -> LogicPassInput {
        LogicPassInput {
            splash_target,
            picker_target,
            splash_repaint_delay: None,
            exposure,
        }
    }

    fn target(x: f64, y: f64) -> rappel_core::Point {
        rappel_core::Point { x, y }
    }

    fn physical(x: i32, y: i32) -> PhysicalPoint {
        PhysicalPoint { x, y }
    }

    fn error_lines(file: &Path) -> Vec<String> {
        let text = fs::read_to_string(file).unwrap();
        text.lines()
            .filter(|line| line.contains("ERROR"))
            .map(str::to_owned)
            .collect()
    }

    fn assert_deferred_cancel_failure(
        name: &str,
        (fake, mut root): (FakeWindowPort, RootWindow<FakeWindowPort>),
        message: &str,
        hwnd: WindowHandle,
    ) {
        let dir = TempDir::new(name);
        let (file, subscriber) = diagnostics_writer(&dir);
        fake.set_visibility(Some(true));
        assert_eq!(
            root.visibility_command(VisibilityCommand::Hide)
                .repaint_after,
            None
        );
        assert!(fake.calls().is_empty());

        fake.set_visibility(Some(false));
        fake.fail_next(WindowOp::Uncloak, E_FAIL);
        tracing::subscriber::with_default(subscriber, || {
            assert_eq!(
                root.logic_pass(logic_input(None, None, WindowExposure::Shown))
                    .repaint_after,
                None
            );
        });
        assert_eq!(fake.calls(), vec![WindowCall::Uncloak(hwnd)]);
        let errors = error_lines(&file);
        assert_eq!(errors.len(), 1, "{name}: {errors:?}");
        assert!(
            errors[0].contains(&format!("{message}: HRESULT 0x80004005")),
            "{name}: {errors:?}"
        );

        assert_eq!(
            root.logic_pass(logic_input(None, None, WindowExposure::Shown))
                .repaint_after,
            None
        );
        assert_eq!(fake.calls(), vec![WindowCall::Uncloak(hwnd)]);
    }

    #[test]
    fn startup_orders_shadow_transparency_transitions_and_cloak() {
        let (fake, mut root) = started_root(Some(true), Some(ROOT_HWND));
        assert_eq!(
            fake.calls(),
            vec![
                WindowCall::SetUndecoratedShadow(false),
                WindowCall::EnableTransparentBackground(ROOT_HWND),
                WindowCall::DisableWindowTransitions(ROOT_HWND),
                WindowCall::Cloak(ROOT_HWND),
            ]
        );
        fake.clear_calls();

        let first = root.logic_pass(logic_input(None, None, WindowExposure::Shown));
        assert_eq!(first.repaint_after, None);
        assert!(fake.calls().is_empty());

        let second = root.logic_pass(logic_input(None, None, WindowExposure::Shown));
        assert_eq!(second.repaint_after, None);
        assert_eq!(fake.calls(), vec![WindowCall::Uncloak(ROOT_HWND)]);
    }

    #[test]
    fn startup_without_a_root_makes_no_calls_and_no_pending_cloak() {
        let fake = FakeWindowPort::new();
        fake.set_hwnd(Some(ROOT_HWND));
        let mut root = RootWindow::new(fake.clone());
        assert!(fake.calls().is_empty());

        for _ in 0..REVEAL_FALLBACK_PASSES {
            let effects = root.logic_pass(logic_input(None, None, WindowExposure::Shown));
            assert_eq!(effects.repaint_after, None);
        }
        assert!(fake.calls().is_empty());
    }

    #[test]
    fn startup_without_a_win32_handle_disables_shadow_only_and_skips_dwm() {
        for visibility in [Some(true), Some(false)] {
            let (fake, mut root) = started_root(visibility, None);
            assert_eq!(fake.calls(), vec![WindowCall::SetUndecoratedShadow(false)]);
            fake.clear_calls();
            for _ in 0..REVEAL_FALLBACK_PASSES {
                let effects = root.logic_pass(logic_input(None, None, WindowExposure::Shown));
                assert_eq!(effects.repaint_after, None);
            }
            assert!(fake.calls().is_empty());
        }
    }

    #[test]
    fn startup_logs_one_error_when_transparency_fails_and_still_disables_transitions_and_cloaks() {
        let dir = TempDir::new("startup-transparency-failure");
        let (file, subscriber) = diagnostics_writer(&dir);
        let fake = FakeWindowPort::new();
        fake.set_visibility(Some(true));
        fake.set_hwnd(Some(ROOT_HWND));
        fake.fail_next(WindowOp::EnableTransparentBackground, E_FAIL);
        let mut root =
            tracing::subscriber::with_default(subscriber, || RootWindow::new(fake.clone()));

        assert_eq!(
            fake.calls(),
            vec![
                WindowCall::SetUndecoratedShadow(false),
                WindowCall::EnableTransparentBackground(ROOT_HWND),
                WindowCall::DisableWindowTransitions(ROOT_HWND),
                WindowCall::Cloak(ROOT_HWND),
            ]
        );
        let errors = error_lines(&file);
        assert_eq!(errors.len(), 1, "{errors:?}");
        assert!(
            errors[0]
                .contains("could not enable transparent window background: HRESULT 0x80004005"),
            "{errors:?}"
        );

        fake.clear_calls();
        assert_eq!(
            root.logic_pass(logic_input(None, None, WindowExposure::Shown))
                .repaint_after,
            None
        );
        assert_eq!(
            root.logic_pass(logic_input(None, None, WindowExposure::Shown))
                .repaint_after,
            None
        );
        assert_eq!(fake.calls(), vec![WindowCall::Uncloak(ROOT_HWND)]);
    }

    #[test]
    fn startup_logs_one_error_when_disabling_transitions_fails_and_still_cloaks() {
        let dir = TempDir::new("startup-transition-failure");
        let (file, subscriber) = diagnostics_writer(&dir);
        let fake = FakeWindowPort::new();
        fake.set_visibility(Some(true));
        fake.set_hwnd(Some(ROOT_HWND));
        fake.fail_next(WindowOp::DisableWindowTransitions, E_FAIL);
        let mut root =
            tracing::subscriber::with_default(subscriber, || RootWindow::new(fake.clone()));

        assert_eq!(
            fake.calls(),
            vec![
                WindowCall::SetUndecoratedShadow(false),
                WindowCall::EnableTransparentBackground(ROOT_HWND),
                WindowCall::DisableWindowTransitions(ROOT_HWND),
                WindowCall::Cloak(ROOT_HWND),
            ]
        );
        let errors = error_lines(&file);
        assert_eq!(errors.len(), 1, "{errors:?}");
        assert!(
            errors[0].contains("could not disable window transitions: HRESULT 0x80004005"),
            "{errors:?}"
        );

        fake.clear_calls();
        assert_eq!(
            root.logic_pass(logic_input(None, None, WindowExposure::Shown))
                .repaint_after,
            None
        );
        assert_eq!(
            root.logic_pass(logic_input(None, None, WindowExposure::Shown))
                .repaint_after,
            None
        );
        assert_eq!(fake.calls(), vec![WindowCall::Uncloak(ROOT_HWND)]);
    }

    #[test]
    fn startup_logs_one_error_when_cloaking_fails_and_leaves_no_pending_cloak() {
        let dir = TempDir::new("startup-cloak-failure");
        let (file, subscriber) = diagnostics_writer(&dir);
        let fake = FakeWindowPort::new();
        fake.set_visibility(Some(true));
        fake.set_hwnd(Some(ROOT_HWND));
        fake.fail_next(WindowOp::Cloak, E_FAIL);
        let mut root =
            tracing::subscriber::with_default(subscriber, || RootWindow::new(fake.clone()));

        assert_eq!(
            fake.calls(),
            vec![
                WindowCall::SetUndecoratedShadow(false),
                WindowCall::EnableTransparentBackground(ROOT_HWND),
                WindowCall::DisableWindowTransitions(ROOT_HWND),
                WindowCall::Cloak(ROOT_HWND),
            ]
        );
        let errors = error_lines(&file);
        assert_eq!(errors.len(), 1, "{errors:?}");
        assert!(
            errors[0].contains("could not cloak splash window: HRESULT 0x80004005"),
            "{errors:?}"
        );

        fake.clear_calls();
        for _ in 0..REVEAL_FALLBACK_PASSES {
            assert_eq!(
                root.logic_pass(logic_input(None, None, WindowExposure::Shown))
                    .repaint_after,
                None
            );
        }
        assert!(fake.calls().is_empty());
    }

    #[test]
    fn picker_shadow_restore_is_skipped_when_not_requested() {
        let fake = FakeWindowPort::new();
        let mut root = RootWindow::new(fake.clone());
        fake.set_visibility(Some(true));

        root.restore_picker_shadow(false);

        assert!(fake.calls().is_empty());
    }

    #[test]
    fn picker_shadow_restore_enables_shadow_once_when_requested_with_a_root() {
        for hwnd in [None, Some(ROOT_HWND)] {
            let (fake, mut root) = started_root(Some(true), hwnd);
            fake.clear_calls();

            root.restore_picker_shadow(true);
            assert_eq!(fake.calls(), vec![WindowCall::SetUndecoratedShadow(true)]);

            root.restore_picker_shadow(false);
            assert_eq!(fake.calls(), vec![WindowCall::SetUndecoratedShadow(true)]);
        }
    }

    #[test]
    fn picker_shadow_restore_without_a_root_logs_one_error_and_continues() {
        let dir = TempDir::new("shadow-restore-missing-root");
        let (file, subscriber) = diagnostics_writer(&dir);
        let fake = FakeWindowPort::new();
        let mut root = RootWindow::new(fake.clone());

        tracing::subscriber::with_default(subscriber, || {
            root.restore_picker_shadow(true);
            root.restore_picker_shadow(false);
        });

        assert!(fake.calls().is_empty());
        let errors = error_lines(&file);
        assert_eq!(errors.len(), 1, "{errors:?}");
        assert!(
            errors[0].contains("could not restore picker window shadow: root window unavailable"),
            "{errors:?}"
        );
    }

    #[test]
    fn cloaked_splash_waits_through_the_first_logic_pass() {
        let (fake, mut root) = splash_root();

        let effects = root.logic_pass(logic_input(None, None, WindowExposure::Shown));

        assert_eq!(effects.repaint_after, None);
        assert!(fake.calls().is_empty());
    }

    #[test]
    fn cloaked_splash_reveals_on_the_next_pass_without_a_pending_placement() {
        let (fake, mut root) = splash_root();

        assert_eq!(
            root.logic_pass(logic_input(None, None, WindowExposure::Shown))
                .repaint_after,
            None
        );
        assert!(fake.calls().is_empty());

        assert_eq!(
            root.logic_pass(logic_input(None, None, WindowExposure::Shown))
                .repaint_after,
            None
        );
        assert_eq!(fake.calls(), vec![WindowCall::Uncloak(ROOT_HWND)]);

        assert_eq!(
            root.logic_pass(logic_input(None, None, WindowExposure::Shown))
                .repaint_after,
            None
        );
        assert_eq!(fake.calls(), vec![WindowCall::Uncloak(ROOT_HWND)]);
    }

    #[test]
    fn cloaked_splash_waits_for_the_requested_placement_to_land() {
        let (fake, mut root) = splash_root();
        let target = target(300.0, 260.0);
        fake.set_outer_position(Some(physical(0, 0)));

        assert_eq!(
            root.logic_pass(logic_input(Some(target), None, WindowExposure::Shown))
                .repaint_after,
            None
        );
        assert_eq!(
            root.logic_pass(logic_input(Some(target), None, WindowExposure::Shown))
                .repaint_after,
            None
        );
        assert!(fake.calls().is_empty());

        fake.set_outer_position(Some(physical(300, 260)));
        assert_eq!(
            root.logic_pass(logic_input(Some(target), None, WindowExposure::Shown))
                .repaint_after,
            None
        );
        assert_eq!(fake.calls(), vec![WindowCall::Uncloak(ROOT_HWND)]);
    }

    #[test]
    fn cloaked_splash_reveals_after_the_fallback_when_placement_never_lands() {
        let (fake, mut root) = splash_root();
        let target = target(300.0, 260.0);
        fake.set_outer_position(Some(physical(0, 0)));

        for _ in 1..REVEAL_FALLBACK_PASSES {
            assert_eq!(
                root.logic_pass(logic_input(Some(target), None, WindowExposure::Shown))
                    .repaint_after,
                None
            );
            assert!(fake.calls().is_empty());
        }

        assert_eq!(
            root.logic_pass(logic_input(Some(target), None, WindowExposure::Shown))
                .repaint_after,
            None
        );
        assert_eq!(fake.calls(), vec![WindowCall::Uncloak(ROOT_HWND)]);
    }

    #[test]
    fn cloaked_picker_waits_through_the_first_logic_pass_then_reveals_without_a_target() {
        let (fake, mut root) = picker_root();

        assert_eq!(
            root.logic_pass(logic_input(None, None, WindowExposure::Shown))
                .repaint_after,
            Some(Duration::ZERO)
        );
        assert!(fake.calls().is_empty());

        assert_eq!(
            root.logic_pass(logic_input(None, None, WindowExposure::Shown))
                .repaint_after,
            None
        );
        assert_eq!(fake.calls(), vec![WindowCall::Uncloak(PICKER_HWND)]);
    }

    #[test]
    fn cloaked_picker_waits_for_the_requested_placement_to_land() {
        let (fake, mut root) = picker_root();
        let target = target(300.0, 260.0);
        fake.set_outer_position(Some(physical(0, 0)));

        assert_eq!(
            root.logic_pass(logic_input(None, Some(target), WindowExposure::Shown))
                .repaint_after,
            Some(Duration::ZERO)
        );
        assert_eq!(
            root.logic_pass(logic_input(None, Some(target), WindowExposure::Shown))
                .repaint_after,
            Some(Duration::ZERO)
        );
        assert!(fake.calls().is_empty());

        fake.set_outer_position(Some(physical(300, 260)));
        assert_eq!(
            root.logic_pass(logic_input(None, Some(target), WindowExposure::Shown))
                .repaint_after,
            None
        );
        assert_eq!(fake.calls(), vec![WindowCall::Uncloak(PICKER_HWND)]);
    }

    #[test]
    fn cloaked_picker_waits_through_the_first_logic_pass_even_when_already_landed() {
        let (fake, mut root) = picker_root();
        let target = target(300.0, 260.0);
        fake.set_outer_position(Some(physical(300, 260)));

        assert_eq!(
            root.logic_pass(logic_input(None, Some(target), WindowExposure::Shown))
                .repaint_after,
            Some(Duration::ZERO)
        );
        assert!(fake.calls().is_empty());

        assert_eq!(
            root.logic_pass(logic_input(None, Some(target), WindowExposure::Shown))
                .repaint_after,
            None
        );
        assert_eq!(fake.calls(), vec![WindowCall::Uncloak(PICKER_HWND)]);
    }

    #[test]
    fn cloaked_picker_reveals_after_the_fallback_when_placement_never_lands() {
        let (fake, mut root) = picker_root();
        let target = target(300.0, 260.0);
        fake.set_outer_position(Some(physical(0, 0)));

        for _ in 1..REVEAL_FALLBACK_PASSES {
            assert_eq!(
                root.logic_pass(logic_input(None, Some(target), WindowExposure::Shown))
                    .repaint_after,
                Some(Duration::ZERO)
            );
            assert!(fake.calls().is_empty());
        }

        assert_eq!(
            root.logic_pass(logic_input(None, Some(target), WindowExposure::Shown))
                .repaint_after,
            None
        );
        assert_eq!(fake.calls(), vec![WindowCall::Uncloak(PICKER_HWND)]);
    }

    #[test]
    fn unavailable_physical_observation_waits_then_uses_the_fallback() {
        let dir = TempDir::new("unavailable-outer-position");
        let (file, subscriber) = diagnostics_writer(&dir);
        let fake = FakeWindowPort::new();
        fake.set_visibility(Some(false));
        fake.set_hwnd(Some(ROOT_HWND));

        tracing::subscriber::with_default(subscriber, || {
            let mut root = RootWindow::new(fake.clone());
            fake.clear_calls();
            let target = target(300.0, 260.0);

            for _ in 1..REVEAL_FALLBACK_PASSES {
                assert_eq!(
                    root.logic_pass(logic_input(Some(target), None, WindowExposure::Shown))
                        .repaint_after,
                    None
                );
                assert!(fake.calls().is_empty());
            }

            assert_eq!(
                root.logic_pass(logic_input(Some(target), None, WindowExposure::Shown))
                    .repaint_after,
                None
            );
        });

        assert_eq!(fake.calls(), vec![WindowCall::Uncloak(ROOT_HWND)]);
        let text = fs::read_to_string(&file).unwrap();
        assert!(!text.contains("ERROR"), "{text}");
    }

    #[test]
    fn splash_uncloak_failure_logs_once_and_clears_immediately() {
        let (fake, mut root) = splash_root();
        let dir = TempDir::new("splash-uncloak-failure");
        let (file, subscriber) = diagnostics_writer(&dir);
        fake.fail_next(WindowOp::Uncloak, E_FAIL);

        assert_eq!(
            root.logic_pass(logic_input(None, None, WindowExposure::Shown))
                .repaint_after,
            None
        );
        assert!(fake.calls().is_empty());

        tracing::subscriber::with_default(subscriber, || {
            assert_eq!(
                root.logic_pass(logic_input(None, None, WindowExposure::Shown))
                    .repaint_after,
                None
            );
        });
        assert_eq!(fake.calls(), vec![WindowCall::Uncloak(ROOT_HWND)]);
        let errors = error_lines(&file);
        assert_eq!(errors.len(), 1, "{errors:?}");
        assert!(
            errors[0].contains("could not reveal splash window: HRESULT 0x80004005"),
            "{errors:?}"
        );

        assert_eq!(
            root.logic_pass(logic_input(None, None, WindowExposure::Shown))
                .repaint_after,
            None
        );
        assert_eq!(fake.calls(), vec![WindowCall::Uncloak(ROOT_HWND)]);
    }

    #[test]
    fn picker_uncloak_failure_retries_on_the_next_logic_pass_before_the_fallback() {
        let (fake, mut root) = picker_root();
        let target = target(300.0, 260.0);
        fake.set_outer_position(Some(physical(300, 260)));
        fake.fail_next(WindowOp::Uncloak, E_FAIL);
        let dir = TempDir::new("picker-uncloak-retry");
        let (file, subscriber) = diagnostics_writer(&dir);

        assert_eq!(
            root.logic_pass(logic_input(None, Some(target), WindowExposure::Shown))
                .repaint_after,
            Some(Duration::ZERO)
        );
        tracing::subscriber::with_default(subscriber, || {
            assert_eq!(
                root.logic_pass(logic_input(None, Some(target), WindowExposure::Shown))
                    .repaint_after,
                Some(Duration::ZERO)
            );
        });
        assert_eq!(fake.calls(), vec![WindowCall::Uncloak(PICKER_HWND)]);
        let errors = error_lines(&file);
        assert_eq!(errors.len(), 1, "{errors:?}");
        assert!(
            errors[0].contains("could not reveal picker window: HRESULT 0x80004005"),
            "{errors:?}"
        );

        fake.set_outer_position(Some(physical(0, 0)));
        assert_eq!(
            root.logic_pass(logic_input(None, Some(target), WindowExposure::Shown))
                .repaint_after,
            None
        );
        assert_eq!(
            fake.calls(),
            vec![
                WindowCall::Uncloak(PICKER_HWND),
                WindowCall::Uncloak(PICKER_HWND),
            ]
        );

        assert_eq!(
            root.logic_pass(logic_input(None, Some(target), WindowExposure::Shown))
                .repaint_after,
            None
        );
        assert_eq!(
            fake.calls(),
            vec![
                WindowCall::Uncloak(PICKER_HWND),
                WindowCall::Uncloak(PICKER_HWND),
            ]
        );
    }

    #[test]
    fn picker_uncloak_failure_clears_after_three_attempts() {
        let (fake, mut root) = picker_root();
        let target = target(300.0, 260.0);
        fake.set_outer_position(Some(physical(300, 260)));
        for _ in 0..3 {
            fake.fail_next(WindowOp::Uncloak, E_FAIL);
        }
        let dir = TempDir::new("picker-uncloak-three-attempts");
        let (file, subscriber) = diagnostics_writer(&dir);

        tracing::subscriber::with_default(subscriber, || {
            assert_eq!(
                root.logic_pass(logic_input(None, Some(target), WindowExposure::Shown))
                    .repaint_after,
                Some(Duration::ZERO)
            );
            assert!(fake.calls().is_empty());

            for attempt in 1..3 {
                assert_eq!(
                    root.logic_pass(logic_input(None, Some(target), WindowExposure::Shown))
                        .repaint_after,
                    Some(Duration::ZERO)
                );
                assert_eq!(fake.calls().len(), attempt);
            }

            assert_eq!(
                root.logic_pass(logic_input(None, Some(target), WindowExposure::Shown))
                    .repaint_after,
                None
            );
            assert_eq!(fake.calls().len(), 3);

            assert_eq!(
                root.logic_pass(logic_input(None, Some(target), WindowExposure::Shown))
                    .repaint_after,
                None
            );
            assert_eq!(fake.calls().len(), 3);
        });

        assert_eq!(
            fake.calls(),
            vec![
                WindowCall::Uncloak(PICKER_HWND),
                WindowCall::Uncloak(PICKER_HWND),
                WindowCall::Uncloak(PICKER_HWND),
            ]
        );
        let errors = error_lines(&file);
        assert_eq!(errors.len(), 3, "{errors:?}");
        for error in errors {
            assert!(
                error.contains("could not reveal picker window: HRESULT 0x80004005"),
                "{error}"
            );
        }
    }

    #[test]
    fn picker_cloak_arms_only_for_a_hidden_root_window() {
        let fake = FakeWindowPort::new();
        let mut root = RootWindow::new(fake.clone());
        fake.set_hwnd(Some(ROOT_HWND));

        fake.set_visibility(Some(true));
        let effects = root.visibility_command(VisibilityCommand::Summon);
        assert_eq!(effects.repaint_after, None);
        assert!(fake.calls().is_empty());

        fake.set_visibility(None);
        let effects = root.visibility_command(VisibilityCommand::Summon);
        assert_eq!(effects.repaint_after, None);
        assert!(fake.calls().is_empty());

        let fake = FakeWindowPort::new();
        let mut root = RootWindow::new(fake.clone());
        fake.set_visibility(Some(false));
        fake.set_hwnd(Some(ROOT_HWND));
        let effects = root.visibility_command(VisibilityCommand::Summon);
        assert_eq!(effects.repaint_after, Some(Duration::ZERO));
        assert_eq!(fake.calls(), vec![WindowCall::Cloak(ROOT_HWND)]);
    }

    #[test]
    fn summon_arms_focus_and_cloaks_a_hidden_picker_and_requests_immediate_repaint() {
        let fake = FakeWindowPort::new();
        let mut root = RootWindow::new(fake.clone());
        fake.set_visibility(Some(false));
        fake.set_hwnd(Some(ROOT_HWND));

        let effects = root.visibility_command(VisibilityCommand::Summon);

        assert_eq!(
            effects,
            RootWindowEffects {
                repaint_after: Some(Duration::ZERO)
            }
        );
        assert_eq!(fake.calls(), vec![WindowCall::Cloak(ROOT_HWND)]);

        let target = target(300.0, 260.0);
        fake.set_visibility(Some(true));
        fake.set_outer_position(Some(physical(0, 0)));
        let effects = root.logic_pass(logic_input(None, Some(target), WindowExposure::Shown));
        assert_eq!(effects.repaint_after, Some(Duration::ZERO));
        assert_eq!(
            fake.calls(),
            vec![WindowCall::Cloak(ROOT_HWND), WindowCall::Focus(ROOT_HWND),]
        );
    }

    #[test]
    fn summon_with_missing_root_logs_once_and_returns() {
        let dir = TempDir::new("summon-missing-root");
        let (file, subscriber) = diagnostics_writer(&dir);
        let fake = FakeWindowPort::new();
        let mut root = RootWindow::new(fake.clone());

        let effects = tracing::subscriber::with_default(subscriber, || {
            root.visibility_command(VisibilityCommand::Summon)
        });

        assert_eq!(effects.repaint_after, None);
        assert!(fake.calls().is_empty());
        let errors = error_lines(&file);
        assert_eq!(errors.len(), 1, "{errors:?}");
        assert!(
            errors[0].contains("could not arm picker window cloak: root window unavailable"),
            "{errors:?}"
        );

        fake.set_visibility(Some(true));
        fake.set_hwnd(Some(ROOT_HWND));
        fake.set_outer_position(Some(physical(0, 0)));
        let target = target(0.0, 0.0);
        let effects = root.logic_pass(logic_input(None, Some(target), WindowExposure::Shown));
        assert_eq!(effects.repaint_after, None);
        assert_eq!(fake.calls(), vec![WindowCall::Focus(ROOT_HWND)]);
    }

    #[test]
    fn summon_with_hidden_root_and_missing_hwnd_logs_once_without_cloak() {
        let dir = TempDir::new("summon-missing-hwnd");
        let (file, subscriber) = diagnostics_writer(&dir);
        let fake = FakeWindowPort::new();
        let mut root = RootWindow::new(fake.clone());
        fake.set_visibility(Some(false));
        fake.set_hwnd(None);

        let effects = tracing::subscriber::with_default(subscriber, || {
            root.visibility_command(VisibilityCommand::Summon)
        });

        assert_eq!(effects.repaint_after, None);
        assert!(fake.calls().is_empty());
        let errors = error_lines(&file);
        assert_eq!(errors.len(), 1, "{errors:?}");
        assert!(
            errors[0].contains("could not arm picker window cloak: missing Win32 HWND"),
            "{errors:?}"
        );
    }

    #[test]
    fn summon_cloak_failure_logs_once_and_leaves_no_pending_cloak() {
        let dir = TempDir::new("summon-cloak-failure");
        let (file, subscriber) = diagnostics_writer(&dir);
        let fake = FakeWindowPort::new();
        let mut root = RootWindow::new(fake.clone());
        fake.set_visibility(Some(false));
        fake.set_hwnd(Some(ROOT_HWND));
        fake.fail_next(WindowOp::Cloak, E_FAIL);

        let effects = tracing::subscriber::with_default(subscriber, || {
            root.visibility_command(VisibilityCommand::Summon)
        });

        assert_eq!(effects.repaint_after, None);
        assert_eq!(fake.calls(), vec![WindowCall::Cloak(ROOT_HWND)]);
        let errors = error_lines(&file);
        assert_eq!(errors.len(), 1, "{errors:?}");
        assert!(
            errors[0].contains("could not cloak picker window: HRESULT 0x80004005"),
            "{errors:?}"
        );

        for _ in 0..REVEAL_FALLBACK_PASSES {
            assert_eq!(
                root.logic_pass(logic_input(None, None, WindowExposure::Shown))
                    .repaint_after,
                None
            );
        }
        assert_eq!(fake.calls(), vec![WindowCall::Cloak(ROOT_HWND)]);
    }

    #[test]
    fn rearming_a_picker_cloak_resets_passes_failures_and_uses_the_current_target() {
        let fake = FakeWindowPort::new();
        let mut root = RootWindow::new(fake.clone());
        fake.set_visibility(Some(false));
        fake.set_hwnd(Some(PICKER_HWND));
        assert_eq!(
            root.visibility_command(VisibilityCommand::Summon)
                .repaint_after,
            Some(Duration::ZERO)
        );
        let old_target = target(300.0, 260.0);
        let new_target = target(400.0, 300.0);
        fake.set_outer_position(Some(physical(300, 260)));
        fake.fail_next(WindowOp::Uncloak, E_FAIL);
        fake.fail_next(WindowOp::Uncloak, E_FAIL);
        assert_eq!(
            root.logic_pass(logic_input(None, Some(old_target), WindowExposure::Shown))
                .repaint_after,
            Some(Duration::ZERO)
        );
        assert_eq!(
            root.logic_pass(logic_input(None, Some(old_target), WindowExposure::Shown))
                .repaint_after,
            Some(Duration::ZERO)
        );
        assert_eq!(
            root.logic_pass(logic_input(None, Some(old_target), WindowExposure::Shown))
                .repaint_after,
            Some(Duration::ZERO)
        );

        fake.set_hwnd(Some(REARMED_HWND));
        assert_eq!(
            root.visibility_command(VisibilityCommand::Summon)
                .repaint_after,
            Some(Duration::ZERO)
        );
        assert_eq!(
            root.logic_pass(logic_input(None, Some(new_target), WindowExposure::Shown))
                .repaint_after,
            Some(Duration::ZERO)
        );
        assert_eq!(
            root.logic_pass(logic_input(None, Some(new_target), WindowExposure::Shown))
                .repaint_after,
            Some(Duration::ZERO)
        );
        assert_eq!(
            root.logic_pass(logic_input(None, Some(new_target), WindowExposure::Shown))
                .repaint_after,
            Some(Duration::ZERO)
        );

        fake.set_outer_position(Some(physical(400, 300)));
        assert_eq!(
            root.logic_pass(logic_input(None, Some(new_target), WindowExposure::Shown))
                .repaint_after,
            None
        );
        assert_eq!(
            fake.calls(),
            vec![
                WindowCall::Cloak(PICKER_HWND),
                WindowCall::Uncloak(PICKER_HWND),
                WindowCall::Uncloak(PICKER_HWND),
                WindowCall::Uncloak(PICKER_HWND),
                WindowCall::Cloak(REARMED_HWND),
                WindowCall::Uncloak(REARMED_HWND),
            ]
        );
    }

    #[test]
    fn rearming_logs_when_cancelling_the_existing_cloak_fails() {
        let dir = TempDir::new("rearm-cancel-failure");
        let (file, subscriber) = diagnostics_writer(&dir);
        let fake = FakeWindowPort::new();
        let mut root = RootWindow::new(fake.clone());
        fake.set_visibility(Some(false));
        fake.set_hwnd(Some(PICKER_HWND));
        assert_eq!(
            root.visibility_command(VisibilityCommand::Summon)
                .repaint_after,
            Some(Duration::ZERO)
        );
        fake.fail_next(WindowOp::Uncloak, E_FAIL);

        let effects = tracing::subscriber::with_default(subscriber, || {
            root.visibility_command(VisibilityCommand::Summon)
        });

        assert_eq!(effects.repaint_after, Some(Duration::ZERO));
        assert_eq!(
            fake.calls(),
            vec![
                WindowCall::Cloak(PICKER_HWND),
                WindowCall::Uncloak(PICKER_HWND),
                WindowCall::Cloak(PICKER_HWND),
            ]
        );
        let errors = error_lines(&file);
        assert_eq!(errors.len(), 1, "{errors:?}");
        assert!(
            errors[0].contains("could not cancel pending window cloak: HRESULT 0x80004005"),
            "{errors:?}"
        );
    }

    #[test]
    fn focus_failure_logs_one_error_and_clears_without_retry() {
        let (fake, mut root) = picker_root();
        let target = target(300.0, 260.0);
        fake.set_outer_position(Some(physical(0, 0)));
        fake.set_visibility(Some(true));
        fake.fail_next(WindowOp::Focus, E_FAIL);
        let dir = TempDir::new("focus-failure");
        let (file, subscriber) = diagnostics_writer(&dir);

        tracing::subscriber::with_default(subscriber, || {
            assert_eq!(
                root.logic_pass(logic_input(None, Some(target), WindowExposure::Shown))
                    .repaint_after,
                Some(Duration::ZERO)
            );
            assert_eq!(
                root.logic_pass(logic_input(None, Some(target), WindowExposure::Shown))
                    .repaint_after,
                Some(Duration::ZERO)
            );
        });

        assert_eq!(fake.calls(), vec![WindowCall::Focus(PICKER_HWND)]);
        let errors = error_lines(&file);
        assert_eq!(errors.len(), 1, "{errors:?}");
        assert!(
            errors[0].contains("could not focus summoned window: HRESULT 0x80004005"),
            "{errors:?}"
        );
    }

    #[test]
    fn focus_with_missing_hwnd_logs_one_error_and_clears() {
        let (fake, mut root) = picker_root();
        let target = target(300.0, 260.0);
        fake.set_outer_position(Some(physical(0, 0)));
        fake.set_visibility(Some(true));
        fake.set_hwnd(None);
        let dir = TempDir::new("focus-missing-hwnd");
        let (file, subscriber) = diagnostics_writer(&dir);

        tracing::subscriber::with_default(subscriber, || {
            assert_eq!(
                root.logic_pass(logic_input(None, Some(target), WindowExposure::Shown))
                    .repaint_after,
                Some(Duration::ZERO)
            );
        });
        assert!(fake.calls().is_empty());
        let errors = error_lines(&file);
        assert_eq!(errors.len(), 1, "{errors:?}");
        assert!(
            errors[0].contains("could not focus summoned window: missing Win32 HWND"),
            "{errors:?}"
        );

        fake.set_hwnd(Some(PICKER_HWND));
        assert_eq!(
            root.logic_pass(logic_input(None, Some(target), WindowExposure::Shown))
                .repaint_after,
            Some(Duration::ZERO)
        );
        assert!(fake.calls().is_empty());
    }

    #[test]
    fn logic_pass_focuses_before_polling_and_revealing_a_cloak() {
        let (fake, mut root) = picker_root();
        let target = target(300.0, 260.0);
        fake.set_outer_position(Some(physical(300, 260)));

        assert_eq!(
            root.logic_pass(logic_input(None, Some(target), WindowExposure::Shown))
                .repaint_after,
            Some(Duration::ZERO)
        );
        assert!(fake.calls().is_empty());

        fake.set_visibility(Some(true));
        assert_eq!(
            root.logic_pass(logic_input(None, Some(target), WindowExposure::Shown))
                .repaint_after,
            None
        );
        assert_eq!(
            fake.calls(),
            vec![
                WindowCall::Focus(PICKER_HWND),
                WindowCall::Uncloak(PICKER_HWND),
            ]
        );
    }

    #[test]
    fn summon_while_visible_or_unknown_does_not_arm_or_resolve() {
        let (fake, mut root) = picker_root();

        fake.set_visibility(Some(true));
        let effects = root.visibility_command(VisibilityCommand::Summon);
        assert_eq!(effects.repaint_after, None);
        assert!(fake.calls().is_empty());

        fake.set_visibility(None);
        let effects = root.visibility_command(VisibilityCommand::Summon);
        assert_eq!(effects.repaint_after, None);
        assert!(fake.calls().is_empty());

        fake.set_visibility(Some(false));
        assert_eq!(
            root.logic_pass(logic_input(None, None, WindowExposure::Shown))
                .repaint_after,
            Some(Duration::ZERO)
        );
        assert!(fake.calls().is_empty());
        assert_eq!(
            root.logic_pass(logic_input(None, None, WindowExposure::Shown))
                .repaint_after,
            None
        );
        assert_eq!(fake.calls(), vec![WindowCall::Uncloak(PICKER_HWND)]);

        let (fake, mut root) = picker_root();
        fake.set_visibility(Some(true));
        root.visibility_command(VisibilityCommand::Hide);
        assert!(fake.calls().is_empty());
        fake.clear_calls();

        let effects = root.visibility_command(VisibilityCommand::Summon);
        assert_eq!(effects.repaint_after, None);
        assert!(fake.calls().is_empty());

        fake.set_visibility(Some(true));
        assert_eq!(
            root.logic_pass(logic_input(None, None, WindowExposure::Shown))
                .repaint_after,
            None
        );
        assert_eq!(fake.calls(), vec![WindowCall::Focus(PICKER_HWND)]);

        fake.clear_calls();
        fake.set_visibility(None);
        let effects = root.visibility_command(VisibilityCommand::Summon);
        assert_eq!(effects.repaint_after, None);
        assert!(fake.calls().is_empty());

        fake.set_visibility(Some(false));
        assert_eq!(
            root.logic_pass(logic_input(None, None, WindowExposure::Shown))
                .repaint_after,
            None
        );
        assert_eq!(fake.calls(), vec![WindowCall::Uncloak(PICKER_HWND)]);
    }

    #[test]
    fn hide_while_visible_defers_picker_uncloak_until_root_reports_hidden_and_suppresses_focus() {
        let (fake, mut root) = picker_root();
        fake.set_visibility(Some(true));

        let effects = root.visibility_command(VisibilityCommand::Hide);

        assert_eq!(effects.repaint_after, None);
        assert!(fake.calls().is_empty());

        assert_eq!(
            root.logic_pass(logic_input(None, None, WindowExposure::Shown))
                .repaint_after,
            None
        );
        assert!(fake.calls().is_empty());

        fake.set_visibility(Some(false));
        assert_eq!(
            root.logic_pass(logic_input(None, None, WindowExposure::Shown))
                .repaint_after,
            None
        );
        assert_eq!(fake.calls(), vec![WindowCall::Uncloak(PICKER_HWND)]);

        assert_eq!(
            root.logic_pass(logic_input(None, None, WindowExposure::Shown))
                .repaint_after,
            None
        );
        assert_eq!(fake.calls(), vec![WindowCall::Uncloak(PICKER_HWND)]);
    }

    #[test]
    fn hide_clears_an_armed_focus_before_it_can_focus_on_a_visible_pass() {
        let (fake, mut root) = picker_root();

        root.visibility_command(VisibilityCommand::Hide);
        assert!(fake.calls().is_empty());

        fake.set_visibility(Some(true));
        assert_eq!(
            root.logic_pass(logic_input(None, None, WindowExposure::Shown))
                .repaint_after,
            None
        );
        assert!(fake.calls().is_empty());

        fake.set_visibility(Some(false));
        assert_eq!(
            root.logic_pass(logic_input(None, None, WindowExposure::Shown))
                .repaint_after,
            None
        );
        assert_eq!(fake.calls(), vec![WindowCall::Uncloak(PICKER_HWND)]);
    }

    #[test]
    fn hide_retires_a_pending_splash_cloak_after_root_becomes_hidden() {
        let (fake, mut root) = splash_root();
        fake.set_visibility(Some(true));

        let effects = root.visibility_command(VisibilityCommand::Hide);

        assert_eq!(effects.repaint_after, None);
        assert!(fake.calls().is_empty());

        fake.set_visibility(Some(false));
        assert_eq!(
            root.logic_pass(logic_input(None, None, WindowExposure::Shown))
                .repaint_after,
            None
        );
        assert_eq!(fake.calls(), vec![WindowCall::Uncloak(ROOT_HWND)]);

        assert_eq!(
            root.logic_pass(logic_input(None, None, WindowExposure::Shown))
                .repaint_after,
            None
        );
        assert_eq!(fake.calls(), vec![WindowCall::Uncloak(ROOT_HWND)]);
    }

    #[test]
    fn hide_deferred_cancel_failure_logs_with_the_purpose_message_and_clears() {
        assert_deferred_cancel_failure(
            "picker",
            picker_root(),
            "could not cancel picker window cloak",
            PICKER_HWND,
        );
        assert_deferred_cancel_failure(
            "splash",
            splash_root(),
            "could not cancel splash window cloak",
            ROOT_HWND,
        );
    }

    #[test]
    fn fresh_summon_resolves_a_deferred_cancel_before_recloaking() {
        let (fake, mut root) = picker_root();
        fake.set_visibility(Some(true));
        root.visibility_command(VisibilityCommand::Hide);
        assert!(fake.calls().is_empty());

        fake.set_visibility(Some(false));
        fake.set_hwnd(Some(REARMED_HWND));
        let effects = root.visibility_command(VisibilityCommand::Summon);

        assert_eq!(effects.repaint_after, Some(Duration::ZERO));
        assert_eq!(
            fake.calls(),
            vec![
                WindowCall::Uncloak(PICKER_HWND),
                WindowCall::Cloak(REARMED_HWND),
            ]
        );

        let target = target(300.0, 260.0);
        fake.set_visibility(Some(true));
        fake.set_outer_position(Some(physical(0, 0)));
        assert_eq!(
            root.logic_pass(logic_input(None, Some(target), WindowExposure::Shown))
                .repaint_after,
            Some(Duration::ZERO)
        );
        assert_eq!(
            fake.calls(),
            vec![
                WindowCall::Uncloak(PICKER_HWND),
                WindowCall::Cloak(REARMED_HWND),
                WindowCall::Focus(REARMED_HWND),
            ]
        );
    }

    #[test]
    fn transparent_windows_clear_color_is_fully_transparent() {
        let root = RootWindow::new(FakeWindowPort::new());

        assert_eq!(root.clear_color(true, &egui::Visuals::default()), [0.0; 4]);
    }

    #[test]
    fn pending_picker_cloak_requests_immediate_repaint_over_other_schedules() {
        let splash = Duration::from_millis(16);
        for exposure in [WindowExposure::Hidden, WindowExposure::Shown] {
            for splash_delay in [None, Some(splash)] {
                let fake = FakeWindowPort::new();
                let mut root = RootWindow::new(fake.clone());
                fake.set_visibility(Some(false));
                fake.set_hwnd(Some(ROOT_HWND));
                assert_eq!(
                    root.visibility_command(VisibilityCommand::Summon)
                        .repaint_after,
                    Some(Duration::ZERO)
                );

                let mut logic = logic_input(None, Some(target(0.0, 0.0)), exposure);
                logic.splash_repaint_delay = splash_delay;
                assert_eq!(root.logic_pass(logic).repaint_after, Some(Duration::ZERO));
                assert_eq!(
                    root.ui_pass(UiPassInput {
                        splash_repaint_delay: splash_delay,
                        exposure,
                    })
                    .repaint_after,
                    Some(Duration::ZERO)
                );
                assert_eq!(fake.calls(), vec![WindowCall::Cloak(ROOT_HWND)]);
            }
        }
    }

    #[test]
    fn deferred_hide_cancel_does_not_keep_the_picker_repaint_schedule() {
        let splash = Duration::from_millis(16);
        let cases = [
            (
                WindowExposure::Hidden,
                None,
                Some(Duration::from_millis(100)),
            ),
            (WindowExposure::Hidden, Some(splash), Some(splash)),
            (WindowExposure::Shown, Some(splash), Some(splash)),
            (WindowExposure::Shown, None, None),
        ];
        for (exposure, splash_delay, expected) in cases {
            let (fake, mut root) = picker_root();
            fake.set_visibility(Some(true));
            assert_eq!(
                root.visibility_command(VisibilityCommand::Hide)
                    .repaint_after,
                None
            );
            assert!(fake.calls().is_empty());

            let mut logic = logic_input(None, Some(target(0.0, 0.0)), exposure);
            logic.splash_repaint_delay = splash_delay;
            assert_eq!(root.logic_pass(logic).repaint_after, expected);
            assert_eq!(
                root.ui_pass(UiPassInput {
                    splash_repaint_delay: splash_delay,
                    exposure,
                })
                .repaint_after,
                expected
            );
            assert!(fake.calls().is_empty());
        }
    }

    #[test]
    fn pending_splash_cloak_keeps_the_normal_splash_and_hidden_delays() {
        let splash = Duration::from_millis(16);
        let cases = [
            (
                WindowExposure::Hidden,
                None,
                Some(Duration::from_millis(100)),
            ),
            (WindowExposure::Hidden, Some(splash), Some(splash)),
            (WindowExposure::Shown, Some(splash), Some(splash)),
            (WindowExposure::Shown, None, None),
        ];
        for (exposure, splash_delay, expected) in cases {
            let (fake, mut root) = splash_root();
            let mut logic = logic_input(None, None, exposure);
            logic.splash_repaint_delay = splash_delay;
            assert_eq!(root.logic_pass(logic).repaint_after, expected);
            assert_eq!(
                root.ui_pass(UiPassInput {
                    splash_repaint_delay: splash_delay,
                    exposure,
                })
                .repaint_after,
                expected
            );
            assert!(fake.calls().is_empty());
        }
    }

    #[test]
    fn logic_and_ui_passes_return_the_same_repaint_schedule() {
        for exposure in [WindowExposure::Hidden, WindowExposure::Shown] {
            for splash_delay in [None, Some(Duration::from_millis(16))] {
                let mut root = RootWindow::new(FakeWindowPort::new());
                let mut logic = logic_input(None, None, exposure);
                logic.splash_repaint_delay = splash_delay;
                let logic_effect = root.logic_pass(logic).repaint_after;
                let ui_effect = root
                    .ui_pass(UiPassInput {
                        splash_repaint_delay: splash_delay,
                        exposure,
                    })
                    .repaint_after;
                assert_eq!(logic_effect, ui_effect);
            }
        }
    }

    #[test]
    fn win32_hwnd_resolves_only_a_present_window_with_a_win32_handle() {
        use std::num::NonZeroIsize;
        use std::ptr::NonNull;

        use raw_window_handle::{AppKitWindowHandle, HandleError, Win32WindowHandle};

        let hwnd = NonZeroIsize::new(0x1234).expect("non-zero handle");
        let win32 = || RawWindowHandle::Win32(Win32WindowHandle::new(hwnd));
        let appkit = RawWindowHandle::AppKit(AppKitWindowHandle::new(NonNull::dangling()));

        assert_eq!(
            resolve_hwnd(true, Ok(win32())),
            Some(WindowHandle::from_raw(hwnd.get()))
        );
        assert_eq!(resolve_hwnd(false, Ok(win32())), None);
        assert_eq!(resolve_hwnd(true, Ok(appkit)), None);
        assert_eq!(resolve_hwnd(true, Err(HandleError::NotSupported)), None);
    }

    #[test]
    fn windows_splash_viewport_is_transparent_frameless_and_non_activating_at_splash_size() {
        let viewport = splash_viewport();

        assert_eq!(viewport.title.as_deref(), Some("Rappel"));
        assert_eq!(viewport.decorations, Some(false));
        assert_eq!(viewport.taskbar, Some(false));
        assert_eq!(viewport.transparent, Some(true));
        assert_eq!(viewport.inner_size, Some(egui::vec2(350.0, 184.0)));
        assert_eq!(viewport.active, Some(false));
        assert_eq!(viewport.window_level, Some(egui::WindowLevel::AlwaysOnTop));
        assert_eq!(viewport.min_inner_size, None);
        assert_eq!(viewport.mouse_passthrough, None);
    }

    #[test]
    fn pending_focus_arms_on_summon_and_clears_on_hide() {
        let mut pending = PendingFocus::default();
        pending.arm();
        assert!(pending.take_attempt(Some(true)));

        pending.arm();
        pending.clear();
        assert!(!pending.take_attempt(Some(true)));
    }

    #[test]
    fn pending_focus_waits_for_a_visible_root() {
        let mut pending = PendingFocus::default();
        assert!(!pending.take_attempt(Some(true)));

        pending.arm();
        assert!(!pending.take_attempt(None));
        assert!(!pending.take_attempt(Some(false)));
        assert!(pending.take_attempt(Some(true)));
    }

    #[test]
    fn pending_focus_clears_after_one_attempt() {
        let mut pending = PendingFocus::default();
        pending.arm();

        assert!(pending.take_attempt(Some(true)));
        assert!(!pending.take_attempt(Some(true)));
    }

    #[test]
    fn placement_tolerance_accepts_rounding_but_not_a_different_position() {
        let fractional = target(300.5, 259.5);

        assert!(placement_landed(physical(300, 260), fractional));
        assert!(placement_landed(physical(301, 260), fractional));
        assert!(placement_landed(physical(300, 259), fractional));
        assert!(placement_landed(physical(300, 260), target(300.0, 260.0)));
        assert!(placement_landed(physical(301, 260), target(300.0, 260.0)));
        assert!(!placement_landed(physical(301, 260), target(299.5, 260.0)));
        assert!(!placement_landed(physical(302, 260), target(300.5, 259.5)));
        assert!(!placement_landed(physical(300, 258), target(300.5, 259.5)));

        assert!(placement_landed(
            physical(-300, -260),
            target(-300.5, -259.5)
        ));
        assert!(placement_landed(
            physical(-301, -260),
            target(-300.5, -259.5)
        ));
        assert!(!placement_landed(
            physical(-301, -260),
            target(-299.5, -260.0)
        ));
        assert!(!placement_landed(
            physical(-300, -258),
            target(-300.0, -259.5)
        ));
    }

    #[test]
    fn mixed_dpi_target_and_observed_position_land_in_physical_pixels() {
        use rappel_core::{Size, WorkArea, placement};

        let work_area = WorkArea {
            left: 0.0,
            top: 0.0,
            right: 1920.0,
            bottom: 1032.0,
        };
        let target = placement(
            work_area,
            Size {
                width: 703.0,
                height: 373.0,
            },
        );
        let rounded = physical(target.x.round() as i32, target.y.round() as i32);

        let (fake, mut root) = picker_root();
        fake.set_outer_position(Some(physical(0, 0)));
        assert_eq!(
            root.logic_pass(logic_input(None, Some(target), WindowExposure::Shown))
                .repaint_after,
            Some(Duration::ZERO)
        );
        assert!(fake.calls().is_empty());

        fake.set_outer_position(Some(rounded));
        assert_eq!(
            root.logic_pass(logic_input(None, Some(target), WindowExposure::Shown))
                .repaint_after,
            None
        );
        assert_eq!(fake.calls(), vec![WindowCall::Uncloak(PICKER_HWND)]);

        let (fake, mut root) = picker_root();
        let offset = physical(rounded.x - 2, rounded.y);
        fake.set_outer_position(Some(offset));
        assert_eq!(
            root.logic_pass(logic_input(None, Some(target), WindowExposure::Shown))
                .repaint_after,
            Some(Duration::ZERO)
        );
        assert!(fake.calls().is_empty());
        assert_eq!(
            root.logic_pass(logic_input(None, Some(target), WindowExposure::Shown))
                .repaint_after,
            Some(Duration::ZERO)
        );
        assert!(fake.calls().is_empty());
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
}
