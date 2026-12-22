use std::cell::RefCell;
use std::collections::VecDeque;
use std::fs;
use std::path::PathBuf;

use rappel_core::{
    CapturedContent, CursorMonitor, Keybind, KeybindChange, KeybindRegistration, NativeShell,
    RestoreOutcome, ShellError, SizeBudget, WakeSignal,
};

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(crate) struct DrainCounts {
    pub(crate) capture_calls: usize,
    pub(crate) captures_taken: usize,
    pub(crate) restore_outcome_calls: usize,
    pub(crate) restore_outcomes_taken: usize,
    pub(crate) keybind_registration_calls: usize,
    pub(crate) keybind_registrations_taken: usize,
    pub(crate) keybind_calls: usize,
    pub(crate) keybinds_taken: usize,
    pub(crate) workspace_change_calls: usize,
    pub(crate) workspace_changes_taken: usize,
    pub(crate) window_exposed_calls: usize,
    pub(crate) window_exposures_taken: usize,
    pub(crate) window_concealed_calls: usize,
    pub(crate) window_concealments_taken: usize,
}

#[derive(Clone)]
pub(crate) struct StartCall {
    pub(crate) size_budget: SizeBudget,
    pub(crate) wake: WakeSignal,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct WriteCall {
    pub(crate) content: CapturedContent,
    pub(crate) outcome: Result<(), ShellError>,
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub(crate) enum ShutdownSettings {
    #[default]
    NotProbed,
    Unreadable,
    Observed(String),
}

#[derive(Default)]
struct FakeState {
    captures: VecDeque<CapturedContent>,
    restore_outcomes: VecDeque<RestoreOutcome>,
    keybind_pressed: bool,
    keybind_registrations: VecDeque<KeybindRegistration>,
    rebind_registration: Option<KeybindRegistration>,
    workspace_changed: bool,
    window_exposed: bool,
    window_concealed: bool,
    cursor_monitor: Option<CursorMonitor>,
    start_error: Option<ShellError>,
    write_error: Option<ShellError>,
    start_calls: Vec<StartCall>,
    set_size_budget_calls: Vec<SizeBudget>,
    write_calls: Vec<WriteCall>,
    summon_count: usize,
    hide_count: usize,
    start_keybind_calls: Vec<Keybind>,
    rebind_keybind_calls: Vec<KeybindChange>,
    shutdown_count: usize,
    shutdown_settings_probe: Option<PathBuf>,
    shutdown_observed_settings: ShutdownSettings,
    drain_counts: DrainCounts,
    cursor_monitor_calls: usize,
    focus_lost_edges: Vec<bool>,
}

pub(crate) struct FakeShell {
    state: RefCell<FakeState>,
}

trait DrainOutcome {
    fn was_taken(&self) -> bool;
}

impl<T> DrainOutcome for Option<T> {
    fn was_taken(&self) -> bool {
        self.is_some()
    }
}

impl DrainOutcome for bool {
    fn was_taken(&self) -> bool {
        *self
    }
}

fn record_drain<T: DrainOutcome>(
    calls: &mut usize,
    taken: &mut usize,
    take: impl FnOnce() -> T,
) -> T {
    *calls += 1;
    let value = take();
    if value.was_taken() {
        *taken += 1;
    }
    value
}

impl FakeShell {
    pub(crate) fn new() -> Self {
        Self {
            state: RefCell::new(FakeState::default()),
        }
    }

    pub(crate) fn push_capture(&mut self, content: CapturedContent) {
        self.state.get_mut().captures.push_back(content);
    }

    pub(crate) fn push_restore_outcome(&mut self, outcome: RestoreOutcome) {
        self.state.get_mut().restore_outcomes.push_back(outcome);
    }

    pub(crate) fn set_keybind_pressed(&mut self, pressed: bool) {
        self.state.get_mut().keybind_pressed = pressed;
    }

    pub(crate) fn push_keybind_registration(&mut self, registration: KeybindRegistration) {
        self.state
            .get_mut()
            .keybind_registrations
            .push_back(registration);
    }

    pub(crate) fn set_rebind_registration(&mut self, registration: Option<KeybindRegistration>) {
        self.state.get_mut().rebind_registration = registration;
    }

    pub(crate) fn set_workspace_changed(&mut self, changed: bool) {
        self.state.get_mut().workspace_changed = changed;
    }

    pub(crate) fn set_window_exposed(&mut self, exposed: bool) {
        self.state.get_mut().window_exposed = exposed;
    }

    pub(crate) fn set_window_concealed(&mut self, concealed: bool) {
        self.state.get_mut().window_concealed = concealed;
    }

    pub(crate) fn set_cursor_monitor(&mut self, monitor: Option<CursorMonitor>) {
        self.state.get_mut().cursor_monitor = monitor;
    }

    pub(crate) fn set_start_error(&mut self, error: Option<ShellError>) {
        self.state.get_mut().start_error = error;
    }

    pub(crate) fn set_write_error(&mut self, error: Option<ShellError>) {
        self.state.get_mut().write_error = error;
    }

    pub(crate) fn start_calls(&self) -> Vec<StartCall> {
        self.state.borrow().start_calls.clone()
    }

    pub(crate) fn set_size_budget_calls(&self) -> Vec<SizeBudget> {
        self.state.borrow().set_size_budget_calls.clone()
    }

    pub(crate) fn write_calls(&self) -> Vec<WriteCall> {
        self.state.borrow().write_calls.clone()
    }

    pub(crate) fn summon_count(&self) -> usize {
        self.state.borrow().summon_count
    }

    pub(crate) fn hide_count(&self) -> usize {
        self.state.borrow().hide_count
    }

    pub(crate) fn start_keybind_calls(&self) -> Vec<Keybind> {
        self.state.borrow().start_keybind_calls.clone()
    }

    pub(crate) fn rebind_keybind_calls(&self) -> Vec<KeybindChange> {
        self.state.borrow().rebind_keybind_calls.clone()
    }

    pub(crate) fn shutdown_count(&self) -> usize {
        self.state.borrow().shutdown_count
    }

    pub(crate) fn set_shutdown_settings_probe(&mut self, path: PathBuf) {
        self.state.get_mut().shutdown_settings_probe = Some(path);
    }

    pub(crate) fn shutdown_observed_settings(&self) -> ShutdownSettings {
        self.state.borrow().shutdown_observed_settings.clone()
    }

    pub(crate) fn drain_counts(&self) -> DrainCounts {
        self.state.borrow().drain_counts
    }

    pub(crate) fn cursor_monitor_calls(&self) -> usize {
        self.state.borrow().cursor_monitor_calls
    }

    pub(crate) fn focus_lost_edges(&self) -> Vec<bool> {
        self.state.borrow().focus_lost_edges.clone()
    }

    pub(crate) fn remaining_captures(&self) -> usize {
        self.state.borrow().captures.len()
    }

    pub(crate) fn remaining_restore_outcomes(&self) -> usize {
        self.state.borrow().restore_outcomes.len()
    }

    pub(crate) fn remaining_keybind_registrations(&self) -> usize {
        self.state.borrow().keybind_registrations.len()
    }

    pub(crate) fn keybind_pressed_armed(&self) -> bool {
        self.state.borrow().keybind_pressed
    }

    pub(crate) fn workspace_changed_armed(&self) -> bool {
        self.state.borrow().workspace_changed
    }

    pub(crate) fn window_exposed_armed(&self) -> bool {
        self.state.borrow().window_exposed
    }

    pub(crate) fn window_concealed_armed(&self) -> bool {
        self.state.borrow().window_concealed
    }
}

impl Default for FakeShell {
    fn default() -> Self {
        Self::new()
    }
}

impl NativeShell for FakeShell {
    fn start(&mut self, wake: WakeSignal, size_budget: SizeBudget) -> Result<(), ShellError> {
        let state = self.state.get_mut();
        let outcome = state.start_error.clone().map_or(Ok(()), Err);
        state.start_calls.push(StartCall { size_budget, wake });
        outcome
    }

    fn set_size_budget(&self, size_budget: SizeBudget) {
        self.state
            .borrow_mut()
            .set_size_budget_calls
            .push(size_budget);
    }

    fn write(&self, content: CapturedContent) -> Result<(), ShellError> {
        let mut state = self.state.borrow_mut();
        let outcome = state.write_error.clone().map_or(Ok(()), Err);
        state.write_calls.push(WriteCall {
            content,
            outcome: outcome.clone(),
        });
        outcome
    }

    fn try_take_capture(&mut self) -> Option<CapturedContent> {
        let state = self.state.get_mut();
        record_drain(
            &mut state.drain_counts.capture_calls,
            &mut state.drain_counts.captures_taken,
            || state.captures.pop_front(),
        )
    }

    fn try_take_restore_outcome(&mut self) -> Option<RestoreOutcome> {
        let state = self.state.get_mut();
        record_drain(
            &mut state.drain_counts.restore_outcome_calls,
            &mut state.drain_counts.restore_outcomes_taken,
            || state.restore_outcomes.pop_front(),
        )
    }

    fn start_keybind(&mut self, saved: &Keybind) {
        self.state.get_mut().start_keybind_calls.push(*saved);
    }

    fn rebind_keybind(&mut self, change: &KeybindChange) {
        let state = self.state.get_mut();
        state.rebind_keybind_calls.push(change.clone());
        if let Some(registration) = state.rebind_registration.take() {
            state.keybind_registrations.push_back(registration);
        }
    }

    fn try_take_keybind_registration(&mut self) -> Option<KeybindRegistration> {
        let state = self.state.get_mut();
        record_drain(
            &mut state.drain_counts.keybind_registration_calls,
            &mut state.drain_counts.keybind_registrations_taken,
            || state.keybind_registrations.pop_front(),
        )
    }

    fn try_take_keybind(&self) -> bool {
        let state = &mut *self.state.borrow_mut();
        record_drain(
            &mut state.drain_counts.keybind_calls,
            &mut state.drain_counts.keybinds_taken,
            || std::mem::take(&mut state.keybind_pressed),
        )
    }

    fn cursor_monitor(&self) -> Option<CursorMonitor> {
        let mut state = self.state.borrow_mut();
        state.cursor_monitor_calls += 1;
        state.cursor_monitor
    }

    fn take_focus_lost(&self, edge: bool) -> bool {
        self.state.borrow_mut().focus_lost_edges.push(edge);
        edge
    }

    fn try_take_workspace_change(&self) -> bool {
        let state = &mut *self.state.borrow_mut();
        record_drain(
            &mut state.drain_counts.workspace_change_calls,
            &mut state.drain_counts.workspace_changes_taken,
            || std::mem::take(&mut state.workspace_changed),
        )
    }

    fn try_take_window_exposed(&self) -> bool {
        let state = &mut *self.state.borrow_mut();
        record_drain(
            &mut state.drain_counts.window_exposed_calls,
            &mut state.drain_counts.window_exposures_taken,
            || std::mem::take(&mut state.window_exposed),
        )
    }

    fn try_take_window_concealed(&self) -> bool {
        let state = &mut *self.state.borrow_mut();
        record_drain(
            &mut state.drain_counts.window_concealed_calls,
            &mut state.drain_counts.window_concealments_taken,
            || std::mem::take(&mut state.window_concealed),
        )
    }

    fn summon(&mut self) {
        self.state.get_mut().summon_count += 1;
    }

    fn hide(&self) {
        self.state.borrow_mut().hide_count += 1;
    }

    fn shutdown(&mut self) {
        let state = self.state.get_mut();
        state.shutdown_count += 1;
        if let Some(path) = state.shutdown_settings_probe.clone() {
            state.shutdown_observed_settings = match fs::read_to_string(path) {
                Ok(contents) => ShutdownSettings::Observed(contents),
                Err(_) => ShutdownSettings::Unreadable,
            };
        }
    }
}
