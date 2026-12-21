//! The launch lifecycle state machine for the UI shell.
//!
//! Owns the launch phases from the Linux first-frame summon through the
//! Windows splash, the hidden-picker handoff and the settled picker, along
//! with the deferred failed-keybind Settings latch and the one-shot shadow
//! restore request. [`UiShell`](crate::UiShell) carries out the effects
//! [`Launch::logic`] returns through its existing operations, while
//! `Visibility` remains the sole owner of shown/hidden. The timeline helpers
//! and placement calculation are pure functions: the module owns launch state
//! and decisions, while [`UiShell`](crate::UiShell) executes their side effects
//! such as loading the Logo texture, queueing placement commands and painting.

use std::time::{Duration, Instant};

use eframe::egui;
use rappel_core::{CursorMonitor, KeybindRegistration};

use crate::logo::Logo;
use crate::viewport_units::ViewportUnits;

const TOTAL_DURATION: Duration = Duration::from_millis(2000);
const FADE_IN_DURATION: Duration = Duration::from_millis(150);
const FADE_OUT_START: Duration = Duration::from_millis(1850);
const FRAME_DELAY: Duration = Duration::from_millis(16);

fn alpha_at(elapsed: Duration) -> f32 {
    if is_expired(elapsed) {
        return 0.0;
    }
    if elapsed < FADE_IN_DURATION {
        return elapsed.as_secs_f32() / FADE_IN_DURATION.as_secs_f32();
    }
    if elapsed < FADE_OUT_START {
        return 1.0;
    }
    let fade_out_duration = TOTAL_DURATION - FADE_OUT_START;
    TOTAL_DURATION.saturating_sub(elapsed).as_secs_f32() / fade_out_duration.as_secs_f32()
}

fn repaint_delay(elapsed: Duration) -> Option<Duration> {
    if is_expired(elapsed) {
        return None;
    }
    if elapsed < FADE_IN_DURATION {
        return Some(FRAME_DELAY);
    }
    if elapsed < FADE_OUT_START {
        return Some(FADE_OUT_START - elapsed);
    }
    Some(FRAME_DELAY.min(TOTAL_DURATION - elapsed))
}

fn is_expired(elapsed: Duration) -> bool {
    elapsed >= TOTAL_DURATION
}

pub(crate) struct Launch {
    phase: LaunchPhase,
    open_settings_on_next_summon: bool,
    pending_shadow_restore: bool,
}

enum LaunchPhase {
    /// Linux normal launch before its first logic pass: the one-shot
    /// first-frame picker summon is still pending.
    PendingFirstSummon,
    /// Windows splash launch.
    Splash(SplashState),
    /// Hidden picker handoff after any splash ending.
    Reconciling(Handoff),
    /// Settled picker lifecycle phase.
    Picker,
}

enum Handoff {
    /// Waiting for the hidden-picker resize to settle.
    Waiting { summon_requested: bool },
    /// The resize wait has ended; the next logic pass enters `Picker` and,
    /// when `summon`, carries out the summon.
    Landed { summon: bool },
}

struct SplashState {
    started: Option<Instant>,
    placement: SplashPlacement,
}

enum SplashPlacement {
    Pending,
    Settled(Option<SplashAnchor>),
}

struct SplashAnchor {
    target: egui::Pos2,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum SplashEnd {
    Expired,
    Cancelled,
    LogoFailed,
}

impl SplashEnd {
    fn summons_picker(self) -> bool {
        matches!(self, Self::Cancelled)
    }
}

impl SplashState {
    fn new() -> Self {
        Self {
            started: None,
            placement: SplashPlacement::Pending,
        }
    }

    fn placement_pending(&self) -> bool {
        matches!(self.placement, SplashPlacement::Pending)
    }
}

/// Centers the splash at the canonical Logo logical size multiplied by the
/// cursor monitor's scale in that monitor's work area.
fn place_splash_on_cursor_monitor(
    units: ViewportUnits,
    cursor_monitor: CursorMonitor,
) -> egui::Pos2 {
    let scale_factor = cursor_monitor.scale_factor;
    let [logical_width, logical_height] = Logo::logical_size();
    let size = rappel_core::Size {
        width: f64::from(logical_width) * scale_factor,
        height: f64::from(logical_height) * scale_factor,
    };
    let top_left = rappel_core::placement(cursor_monitor.work_area, size);
    units.outer_position_from_physical(top_left)
}

pub(crate) struct LaunchInput {
    pub(crate) keybind_pressed: bool,
    pub(crate) tray_clicked: bool,
    pub(crate) cursor_monitor: Option<CursorMonitor>,
    pub(crate) handoff: Option<HandoffProgress>,
    pub(crate) splash_logo_failed: bool,
    pub(crate) viewport_units: ViewportUnits,
}

pub(crate) enum HandoffProgress {
    StillWaiting,
    Landed { landed: bool },
}

pub(crate) struct LaunchOutcome {
    pub(crate) effects: Vec<LaunchEffect>,
    pub(crate) picker: PickerPass,
}

impl LaunchOutcome {
    fn skip() -> Self {
        Self::without_effects(PickerPass::Skip)
    }

    fn without_effects(picker: PickerPass) -> Self {
        Self {
            effects: Vec::new(),
            picker,
        }
    }
}

pub(crate) enum PickerPass {
    /// Launch owns this frame; no picker logic runs.
    Skip,
    /// Run picker logic with the frame's original events.
    OriginalEvents,
    /// Run picker logic with `FrameEvents::default()` (fresh landed summon).
    EmptyEvents,
}

pub(crate) enum LaunchEffect {
    ApplyInterfaceScale,
    /// Linux one-shot first-frame summon: no visibility step, no VisibilityCommand.
    FirstSummon {
        cursor_monitor: Option<CursorMonitor>,
    },
    /// Landed-splash summon: request shown, run the Summon step, record VisibilityCommand::Summon.
    Summon {
        cursor_monitor: Option<CursorMonitor>,
    },
    /// Queue the splash's OuterPosition at the settled placement target.
    PlaceSplash {
        position: egui::Pos2,
    },
    /// Hidden handoff: Visible(false), close picker window, clear query under Always.
    HideViewport,
    /// Stored Window size + expected watch, minimum inner size, WindowLevel Normal, apply scale, close Settings.
    ReconfigureHiddenPicker,
}

pub(crate) enum LaunchUi {
    Splash { opacity: f32 },
    Blank,
    Picker,
}

impl Launch {
    pub(crate) fn new() -> Self {
        Self {
            phase: LaunchPhase::PendingFirstSummon,
            open_settings_on_next_summon: false,
            pending_shadow_restore: false,
        }
    }

    pub(crate) fn begin_splash(&mut self) {
        self.phase = LaunchPhase::Splash(SplashState::new());
    }

    /// True while the first non-cancelled splash pass still has to load the
    /// Logo and settle placement.
    pub(crate) fn splash_placement_pending(&self) -> bool {
        matches!(&self.phase, LaunchPhase::Splash(state) if state.placement_pending())
    }

    pub(crate) fn logic(&mut self, input: LaunchInput) -> LaunchOutcome {
        match &self.phase {
            LaunchPhase::PendingFirstSummon => self.complete_first_summon(input.cursor_monitor),
            LaunchPhase::Reconciling(Handoff::Waiting { summon_requested }) => {
                self.advance_waiting_handoff(*summon_requested, input.handoff)
            }
            LaunchPhase::Reconciling(Handoff::Landed { summon: true }) => {
                self.enter_picker_with_landed_summon(input.cursor_monitor)
            }
            LaunchPhase::Reconciling(Handoff::Landed { summon: false }) => {
                self.enter_picker_without_summon()
            }
            LaunchPhase::Picker => LaunchOutcome::without_effects(PickerPass::OriginalEvents),
            LaunchPhase::Splash(_) => self.advance_splash(input),
        }
    }

    fn complete_first_summon(&mut self, cursor_monitor: Option<CursorMonitor>) -> LaunchOutcome {
        self.phase = LaunchPhase::Picker;
        LaunchOutcome {
            effects: vec![
                LaunchEffect::ApplyInterfaceScale,
                LaunchEffect::FirstSummon { cursor_monitor },
            ],
            picker: PickerPass::OriginalEvents,
        }
    }

    fn advance_waiting_handoff(
        &mut self,
        summon_requested: bool,
        handoff: Option<HandoffProgress>,
    ) -> LaunchOutcome {
        if let Some(HandoffProgress::Landed { landed }) = handoff {
            self.phase = LaunchPhase::Reconciling(Handoff::Landed {
                summon: landed && summon_requested,
            });
        }
        LaunchOutcome::skip()
    }

    fn enter_picker_with_landed_summon(
        &mut self,
        cursor_monitor: Option<CursorMonitor>,
    ) -> LaunchOutcome {
        self.phase = LaunchPhase::Picker;
        LaunchOutcome {
            effects: vec![LaunchEffect::Summon { cursor_monitor }],
            picker: PickerPass::EmptyEvents,
        }
    }

    fn enter_picker_without_summon(&mut self) -> LaunchOutcome {
        self.phase = LaunchPhase::Picker;
        LaunchOutcome::without_effects(PickerPass::OriginalEvents)
    }

    fn advance_splash(&mut self, input: LaunchInput) -> LaunchOutcome {
        let (end, placement_effect) = {
            let LaunchPhase::Splash(state) = &mut self.phase else {
                return LaunchOutcome::skip();
            };
            if input.keybind_pressed || input.tray_clicked {
                (Some(SplashEnd::Cancelled), None)
            } else {
                match Self::settle_splash_placement(
                    state,
                    input.cursor_monitor,
                    input.splash_logo_failed,
                    input.viewport_units,
                ) {
                    Err(end) => (Some(end), None),
                    Ok(placement_effect) => {
                        let expired = state
                            .started
                            .is_some_and(|started| is_expired(started.elapsed()));
                        (expired.then_some(SplashEnd::Expired), placement_effect)
                    }
                }
            }
        };
        if let Some(end) = end {
            let mut outcome = self.finish_splash(end);
            if let Some(effect) = placement_effect {
                outcome.effects.insert(0, effect);
            }
            return outcome;
        }
        LaunchOutcome {
            effects: placement_effect.into_iter().collect(),
            picker: PickerPass::Skip,
        }
    }

    fn settle_splash_placement(
        state: &mut SplashState,
        cursor_monitor: Option<CursorMonitor>,
        splash_logo_failed: bool,
        viewport_units: ViewportUnits,
    ) -> Result<Option<LaunchEffect>, SplashEnd> {
        if !state.placement_pending() {
            return Ok(None);
        }
        if splash_logo_failed {
            return Err(SplashEnd::LogoFailed);
        }
        let (placement, effect) = match cursor_monitor {
            Some(monitor) => {
                let target = place_splash_on_cursor_monitor(viewport_units, monitor);
                (
                    SplashPlacement::Settled(Some(SplashAnchor { target })),
                    Some(LaunchEffect::PlaceSplash { position: target }),
                )
            }
            None => (SplashPlacement::Settled(None), None),
        };
        state.placement = placement;
        Ok(effect)
    }

    /// Starts the splash timeline on the first painted splash frame, if it has
    /// not started yet. Does nothing outside a splash phase.
    pub(crate) fn start_splash_timeline(&mut self, now: Instant) {
        if let LaunchPhase::Splash(state) = &mut self.phase {
            state.started.get_or_insert(now);
        }
    }

    /// The splash opacity to paint at `now`, or which screen the launch gates
    /// this frame. The shell starts the splash timeline before asking.
    pub(crate) fn ui(&self, now: Instant) -> LaunchUi {
        match &self.phase {
            LaunchPhase::Splash(state) => {
                let elapsed = state.started.map_or(Duration::ZERO, |started| {
                    now.saturating_duration_since(started)
                });
                LaunchUi::Splash {
                    opacity: alpha_at(elapsed),
                }
            }
            LaunchPhase::Reconciling(_) => LaunchUi::Blank,
            LaunchPhase::PendingFirstSummon | LaunchPhase::Picker => LaunchUi::Picker,
        }
    }

    pub(crate) fn awaiting_handoff(&self) -> bool {
        matches!(
            self.phase,
            LaunchPhase::Reconciling(Handoff::Waiting { .. })
        )
    }

    /// Returns true when a failed registration should open Settings immediately.
    pub(crate) fn report_keybind_registration(
        &mut self,
        registration: KeybindRegistration,
    ) -> bool {
        match registration {
            KeybindRegistration::Failed => {
                if matches!(
                    self.phase,
                    LaunchPhase::PendingFirstSummon | LaunchPhase::Picker
                ) {
                    self.open_settings_on_next_summon = false;
                    true
                } else {
                    self.open_settings_on_next_summon = true;
                    false
                }
            }
            KeybindRegistration::Registered => {
                self.open_settings_on_next_summon = false;
                false
            }
        }
    }

    pub(crate) fn consume_open_settings_on_summon(&mut self) -> bool {
        std::mem::take(&mut self.open_settings_on_next_summon)
    }

    pub(crate) fn uses_transparent_clear(&self) -> bool {
        match &self.phase {
            LaunchPhase::Splash(_) => true,
            LaunchPhase::Reconciling(Handoff::Waiting { .. }) => true,
            LaunchPhase::Reconciling(Handoff::Landed { .. })
            | LaunchPhase::PendingFirstSummon
            | LaunchPhase::Picker => false,
        }
    }

    pub(crate) fn repaint_delay(&self) -> Option<Duration> {
        let LaunchPhase::Splash(state) = &self.phase else {
            return None;
        };
        let started = state.started?;
        repaint_delay(started.elapsed())
    }

    pub(crate) fn placement_target(&self) -> Option<egui::Pos2> {
        let LaunchPhase::Splash(state) = &self.phase else {
            return None;
        };
        match &state.placement {
            SplashPlacement::Settled(Some(anchor)) => Some(anchor.target),
            SplashPlacement::Pending | SplashPlacement::Settled(None) => None,
        }
    }

    pub(crate) fn take_pending_shadow_restore(&mut self) -> bool {
        std::mem::take(&mut self.pending_shadow_restore)
    }

    fn finish_splash(&mut self, end: SplashEnd) -> LaunchOutcome {
        self.pending_shadow_restore = true;
        self.phase = LaunchPhase::Reconciling(Handoff::Waiting {
            summon_requested: end.summons_picker(),
        });
        LaunchOutcome {
            effects: vec![
                LaunchEffect::HideViewport,
                LaunchEffect::ReconfigureHiddenPicker,
            ],
            picker: PickerPass::Skip,
        }
    }
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use eframe::egui;

    use rappel_core::{CursorMonitor, KeybindRegistration, WorkArea};

    use crate::viewport_units::ViewportUnits;

    use super::test_support::{self, Phase};
    use super::{
        HandoffProgress, Launch, LaunchEffect, LaunchInput, LaunchOutcome, LaunchUi, PickerPass,
        alpha_at, is_expired, repaint_delay,
    };

    fn ms(millis: u64) -> Duration {
        Duration::from_millis(millis)
    }

    fn launch_input() -> LaunchInput {
        LaunchInput {
            keybind_pressed: false,
            tray_clicked: false,
            cursor_monitor: None,
            handoff: None,
            splash_logo_failed: false,
            viewport_units: ViewportUnits::new(1.0, 1.0),
        }
    }

    fn monitor(scale_factor: f64, width: f64, height: f64) -> CursorMonitor {
        CursorMonitor {
            work_area: WorkArea {
                left: 0.0,
                top: 0.0,
                right: width,
                bottom: height,
            },
            scale_factor,
        }
    }

    fn primary_monitor() -> CursorMonitor {
        monitor(1.0, 1920.0, 1032.0)
    }

    fn begun_splash_launch() -> Launch {
        let mut launch = Launch::new();
        launch.begin_splash();
        launch
    }

    fn waiting_launch(summon_requested: bool) -> Launch {
        let mut launch = if summon_requested {
            begun_splash_launch()
        } else {
            let mut launch = begun_splash_launch();
            test_support::set_splash_started(&mut launch, Instant::now() - ms(2000));
            launch
        };
        let outcome = launch.logic(LaunchInput {
            keybind_pressed: summon_requested,
            ..launch_input()
        });
        assert!(matches!(outcome.picker, PickerPass::Skip));
        assert_eq!(
            test_support::phase(&launch),
            Phase::Waiting { summon_requested }
        );
        launch
    }

    fn picker_with_untaken_settings_latch() -> Launch {
        let mut launch = waiting_launch(true);
        assert!(!launch.report_keybind_registration(KeybindRegistration::Failed));
        let outcome = launch.logic(LaunchInput {
            handoff: Some(HandoffProgress::Landed { landed: true }),
            ..launch_input()
        });
        assert!(matches!(outcome.picker, PickerPass::Skip));
        let outcome = launch.logic(LaunchInput { ..launch_input() });
        assert!(matches!(outcome.picker, PickerPass::EmptyEvents));
        assert_eq!(test_support::phase(&launch), Phase::Picker);
        launch
    }

    fn run_ui_pass(launch: &mut Launch) -> LaunchUi {
        let now = Instant::now();
        launch.start_splash_timeline(now);
        launch.ui(now)
    }

    fn assert_handoff_effects(outcome: &LaunchOutcome) {
        assert_eq!(outcome.effects.len(), 2);
        assert!(matches!(outcome.effects[0], LaunchEffect::HideViewport));
        assert!(matches!(
            outcome.effects[1],
            LaunchEffect::ReconfigureHiddenPicker
        ));
        assert!(matches!(outcome.picker, PickerPass::Skip));
    }

    #[test]
    fn alpha_fades_in_holds_and_fades_out_linearly() {
        assert_eq!(alpha_at(ms(0)), 0.0);
        assert!((alpha_at(ms(75)) - 0.5).abs() < 1e-6);
        assert!((alpha_at(ms(30)) - 0.2).abs() < 1e-6);
        assert_eq!(alpha_at(ms(150)), 1.0);
        assert_eq!(alpha_at(ms(600)), 1.0);
        assert_eq!(alpha_at(ms(1000)), 1.0);
        assert_eq!(alpha_at(ms(1850)), 1.0);
        assert!((alpha_at(ms(1925)) - 0.5).abs() < 1e-6);
        assert!((alpha_at(ms(1970)) - 0.2).abs() < 1e-6);
        assert_eq!(alpha_at(ms(2000)), 0.0);
        assert_eq!(alpha_at(ms(2100)), 0.0);
    }

    #[test]
    fn repaint_delay_follows_fade_hold_and_deadline_boundaries() {
        assert_eq!(repaint_delay(ms(0)), Some(ms(16)));
        assert_eq!(repaint_delay(ms(75)), Some(ms(16)));
        assert_eq!(repaint_delay(ms(150)), Some(ms(1700)));
        assert_eq!(repaint_delay(ms(600)), Some(ms(1250)));
        assert_eq!(repaint_delay(ms(1850)), Some(ms(16)));
        assert_eq!(repaint_delay(ms(1925)), Some(ms(16)));
        assert_eq!(repaint_delay(ms(1990)), Some(ms(10)));
        assert_eq!(repaint_delay(ms(2000)), None);
        assert_eq!(repaint_delay(ms(2100)), None);
    }

    #[test]
    fn expiry_happens_at_the_total_duration() {
        assert!(!is_expired(ms(0)));
        assert!(!is_expired(ms(1999)));
        assert!(is_expired(ms(2000)));
        assert!(is_expired(ms(2100)));
    }

    #[test]
    fn fresh_launch_pends_first_summon_and_emits_scale_then_first_summon_then_original_events() {
        let mut launch = Launch::new();
        assert_eq!(test_support::phase(&launch), Phase::PendingFirstSummon);
        assert!(!launch.consume_open_settings_on_summon());
        assert!(!launch.take_pending_shadow_restore());
        let cursor_monitor = primary_monitor();

        let outcome = launch.logic(LaunchInput {
            keybind_pressed: true,
            tray_clicked: true,
            cursor_monitor: Some(cursor_monitor),
            handoff: None,
            ..launch_input()
        });

        assert_eq!(outcome.effects.len(), 2);
        assert!(matches!(
            outcome.effects[0],
            LaunchEffect::ApplyInterfaceScale
        ));
        assert!(matches!(
            outcome.effects[1],
            LaunchEffect::FirstSummon {
                cursor_monitor: Some(monitor)
            } if monitor == cursor_monitor
        ));
        assert!(matches!(outcome.picker, PickerPass::OriginalEvents));
        assert_eq!(test_support::phase(&launch), Phase::Picker);

        let outcome = launch.logic(LaunchInput {
            keybind_pressed: true,
            tray_clicked: true,
            cursor_monitor: Some(cursor_monitor),
            handoff: None,
            ..launch_input()
        });
        assert!(outcome.effects.is_empty());
        assert!(matches!(outcome.picker, PickerPass::OriginalEvents));
        assert_eq!(test_support::phase(&launch), Phase::Picker);
    }

    #[test]
    fn begin_splash_resets_phase_and_keeps_latches() {
        let mut fresh = Launch::new();
        fresh.begin_splash();
        assert_eq!(test_support::phase(&fresh), Phase::Splash);
        assert!(fresh.uses_transparent_clear());
        assert_eq!(fresh.repaint_delay(), None);
        assert_eq!(fresh.placement_target(), None);
        assert!(!fresh.take_pending_shadow_restore());
        assert!(!fresh.take_pending_shadow_restore());

        // Re-entering splash discards a running splash timeline.
        test_support::set_splash_started(&mut fresh, Instant::now());
        assert!(fresh.repaint_delay().is_some());
        fresh.begin_splash();
        assert_eq!(test_support::phase(&fresh), Phase::Splash);
        assert_eq!(fresh.repaint_delay(), None);
        assert_eq!(fresh.placement_target(), None);

        // A deferred prior to re-entry stays set while the shadow latch is
        // still clear.
        let mut launch = begun_splash_launch();
        assert!(!launch.report_keybind_registration(KeybindRegistration::Failed));
        launch.begin_splash();
        assert_eq!(test_support::phase(&launch), Phase::Splash);
        assert_eq!(launch.repaint_delay(), None);
        assert_eq!(launch.placement_target(), None);
        assert!(!launch.take_pending_shadow_restore());
        assert!(launch.consume_open_settings_on_summon());
        assert!(!launch.consume_open_settings_on_summon());

        // A Picker phase with both latches set keeps both across begin_splash.
        let mut launch = picker_with_untaken_settings_latch();
        launch.begin_splash();
        assert_eq!(test_support::phase(&launch), Phase::Splash);
        assert!(launch.uses_transparent_clear());
        assert_eq!(launch.repaint_delay(), None);
        assert_eq!(launch.placement_target(), None);
        assert!(launch.take_pending_shadow_restore());
        assert!(!launch.take_pending_shadow_restore());
        assert!(launch.consume_open_settings_on_summon());
        assert!(!launch.consume_open_settings_on_summon());

        // From PendingFirstSummon the latches start clear and stay clear.
        let mut launch = Launch::new();
        launch.begin_splash();
        assert_eq!(test_support::phase(&launch), Phase::Splash);
        assert!(!launch.take_pending_shadow_restore());
        assert!(!launch.consume_open_settings_on_summon());
    }

    #[test]
    fn splash_cancellation_wins_before_placement_logo_and_expiry_and_ends_once() {
        for (keybind_pressed, tray_clicked) in [(true, false), (false, true), (true, true)] {
            let mut launch = begun_splash_launch();
            test_support::set_splash_started(&mut launch, Instant::now() - ms(2000));

            let outcome = launch.logic(LaunchInput {
                keybind_pressed,
                tray_clicked,
                cursor_monitor: Some(primary_monitor()),
                handoff: None,
                ..launch_input()
            });

            assert_handoff_effects(&outcome);
            assert_eq!(
                test_support::phase(&launch),
                Phase::Waiting {
                    summon_requested: true
                }
            );
            assert!(launch.take_pending_shadow_restore());
            assert!(!launch.take_pending_shadow_restore());

            let outcome = launch.logic(LaunchInput {
                handoff: Some(HandoffProgress::StillWaiting),
                ..launch_input()
            });
            assert!(outcome.effects.is_empty());
            assert!(matches!(outcome.picker, PickerPass::Skip));
            assert_eq!(
                test_support::phase(&launch),
                Phase::Waiting {
                    summon_requested: true
                }
            );
        }
    }

    #[test]
    fn splash_placement_settles_once_with_monitor_and_falls_back_without_one() {
        let mut launch = begun_splash_launch();
        let target_monitor = monitor(1.25, 1000.0, 600.0);
        let target = egui::pos2(140.625, 92.5);

        let outcome = launch.logic(LaunchInput {
            cursor_monitor: Some(target_monitor),
            viewport_units: ViewportUnits::new(1.0, 2.0),
            ..launch_input()
        });

        assert_eq!(outcome.effects.len(), 1);
        assert!(matches!(
            outcome.effects[0],
            LaunchEffect::PlaceSplash { position } if position == target
        ));
        assert!(matches!(outcome.picker, PickerPass::Skip));
        assert_eq!(test_support::phase(&launch), Phase::Splash);
        assert_eq!(launch.placement_target(), Some(target));

        let outcome = launch.logic(LaunchInput {
            cursor_monitor: Some(monitor(2.0, 1920.0, 1080.0)),
            ..launch_input()
        });
        assert!(outcome.effects.is_empty());
        assert!(matches!(outcome.picker, PickerPass::Skip));
        assert_eq!(test_support::phase(&launch), Phase::Splash);
        assert_eq!(launch.placement_target(), Some(target));

        let outcome = launch.logic(LaunchInput {
            keybind_pressed: true,
            ..launch_input()
        });
        assert_handoff_effects(&outcome);
        assert_eq!(
            test_support::phase(&launch),
            Phase::Waiting {
                summon_requested: true
            }
        );
        assert_eq!(launch.placement_target(), None);

        let mut launch = begun_splash_launch();

        let outcome = launch.logic(LaunchInput { ..launch_input() });

        assert!(outcome.effects.is_empty());
        assert!(matches!(outcome.picker, PickerPass::Skip));
        assert_eq!(test_support::phase(&launch), Phase::Splash);
        assert_eq!(launch.placement_target(), None);

        let outcome = launch.logic(LaunchInput {
            cursor_monitor: Some(monitor(1.0, 1920.0, 1080.0)),
            ..launch_input()
        });
        assert!(outcome.effects.is_empty());
        assert!(matches!(outcome.picker, PickerPass::Skip));
        assert_eq!(test_support::phase(&launch), Phase::Splash);
        assert_eq!(launch.placement_target(), None);
    }

    #[test]
    fn splash_logo_failure_ends_hidden_handoff_without_placement_and_wins_over_expiry() {
        let mut launch = begun_splash_launch();
        test_support::set_splash_started(&mut launch, Instant::now() - ms(2000));

        let outcome = launch.logic(LaunchInput {
            cursor_monitor: Some(primary_monitor()),
            splash_logo_failed: true,
            ..launch_input()
        });

        assert_handoff_effects(&outcome);
        assert_eq!(
            test_support::phase(&launch),
            Phase::Waiting {
                summon_requested: false
            }
        );
        assert!(launch.take_pending_shadow_restore());
        assert!(!launch.take_pending_shadow_restore());
        assert_eq!(launch.placement_target(), None);
        assert_eq!(launch.repaint_delay(), None);

        let outcome = launch.logic(LaunchInput {
            handoff: Some(HandoffProgress::StillWaiting),
            ..launch_input()
        });
        assert!(outcome.effects.is_empty());
        assert!(matches!(outcome.picker, PickerPass::Skip));
    }

    #[test]
    fn splash_expiry_only_after_timeline_started_and_ends_expired() {
        let mut launch = begun_splash_launch();

        let outcome = launch.logic(LaunchInput { ..launch_input() });
        assert!(outcome.effects.is_empty());
        assert!(matches!(outcome.picker, PickerPass::Skip));
        assert_eq!(test_support::phase(&launch), Phase::Splash);
        assert_eq!(launch.repaint_delay(), None);

        let outcome = launch.logic(LaunchInput { ..launch_input() });
        assert!(outcome.effects.is_empty());
        assert!(matches!(outcome.picker, PickerPass::Skip));
        assert_eq!(test_support::phase(&launch), Phase::Splash);

        test_support::set_splash_started(&mut launch, Instant::now() - ms(600));
        let outcome = launch.logic(LaunchInput { ..launch_input() });
        assert!(outcome.effects.is_empty());
        assert!(matches!(outcome.picker, PickerPass::Skip));
        assert_eq!(test_support::phase(&launch), Phase::Splash);

        test_support::set_splash_started(&mut launch, Instant::now() - ms(2000));
        let outcome = launch.logic(LaunchInput { ..launch_input() });
        assert_handoff_effects(&outcome);
        assert_eq!(
            test_support::phase(&launch),
            Phase::Waiting {
                summon_requested: false
            }
        );
        assert_eq!(launch.repaint_delay(), None);
        assert_eq!(launch.placement_target(), None);
        assert!(launch.take_pending_shadow_restore());
        assert!(!launch.take_pending_shadow_restore());
    }

    #[test]
    fn handoff_waits_observes_landing_and_requires_next_pass_to_enter_picker() {
        assert!(!Launch::new().awaiting_handoff());
        assert!(!begun_splash_launch().awaiting_handoff());

        for summon_requested in [false, true] {
            for landed in [false, true] {
                let mut launch = waiting_launch(summon_requested);
                assert!(launch.awaiting_handoff());
                assert_eq!(
                    test_support::phase(&launch),
                    Phase::Waiting { summon_requested }
                );

                let outcome = launch.logic(LaunchInput {
                    keybind_pressed: true,
                    tray_clicked: true,
                    cursor_monitor: Some(primary_monitor()),
                    handoff: Some(HandoffProgress::StillWaiting),
                    ..launch_input()
                });
                assert!(outcome.effects.is_empty());
                assert!(matches!(outcome.picker, PickerPass::Skip));
                assert_eq!(
                    test_support::phase(&launch),
                    Phase::Waiting { summon_requested }
                );
                assert!(launch.awaiting_handoff());

                let outcome = launch.logic(LaunchInput {
                    handoff: Some(HandoffProgress::Landed { landed }),
                    ..launch_input()
                });
                assert!(outcome.effects.is_empty());
                assert!(matches!(outcome.picker, PickerPass::Skip));
                assert_eq!(
                    test_support::phase(&launch),
                    Phase::Landed {
                        summon: landed && summon_requested
                    }
                );
                assert!(!launch.awaiting_handoff());

                let monitor = primary_monitor();
                let outcome = launch.logic(LaunchInput {
                    cursor_monitor: Some(monitor),
                    ..launch_input()
                });
                assert_eq!(test_support::phase(&launch), Phase::Picker);
                assert!(!launch.awaiting_handoff());
                if landed && summon_requested {
                    assert_eq!(outcome.effects.len(), 1);
                    assert!(matches!(
                        outcome.effects[0],
                        LaunchEffect::Summon {
                            cursor_monitor: Some(cursor_monitor)
                        } if cursor_monitor == monitor
                    ));
                    assert!(matches!(outcome.picker, PickerPass::EmptyEvents));
                } else {
                    assert!(outcome.effects.is_empty());
                    assert!(matches!(outcome.picker, PickerPass::OriginalEvents));
                }
            }
        }
    }

    #[test]
    fn failed_keybind_settings_latch_transitions_across_all_phases() {
        let mut launch = Launch::new();
        assert!(launch.report_keybind_registration(KeybindRegistration::Failed));
        assert!(!launch.consume_open_settings_on_summon());
        assert!(!launch.report_keybind_registration(KeybindRegistration::Registered));
        assert!(!launch.consume_open_settings_on_summon());

        let mut launch = test_support::picker();
        assert!(launch.report_keybind_registration(KeybindRegistration::Failed));
        assert!(!launch.consume_open_settings_on_summon());
        assert!(!launch.report_keybind_registration(KeybindRegistration::Registered));
        assert!(!launch.consume_open_settings_on_summon());

        let mut launch = begun_splash_launch();
        assert!(!launch.report_keybind_registration(KeybindRegistration::Failed));
        assert!(launch.consume_open_settings_on_summon());
        assert!(!launch.consume_open_settings_on_summon());
        assert!(!launch.report_keybind_registration(KeybindRegistration::Failed));
        assert!(!launch.report_keybind_registration(KeybindRegistration::Registered));
        assert!(!launch.consume_open_settings_on_summon());

        for summon_requested in [false, true] {
            let mut launch = waiting_launch(summon_requested);
            assert!(!launch.report_keybind_registration(KeybindRegistration::Failed));
            assert!(launch.consume_open_settings_on_summon());
            assert!(!launch.consume_open_settings_on_summon());
            assert!(!launch.report_keybind_registration(KeybindRegistration::Failed));
            assert!(!launch.report_keybind_registration(KeybindRegistration::Registered));
            assert!(!launch.consume_open_settings_on_summon());
        }

        for summon_requested in [false, true] {
            let mut launch = waiting_launch(summon_requested);
            let outcome = launch.logic(LaunchInput {
                handoff: Some(HandoffProgress::Landed { landed: true }),
                ..launch_input()
            });
            assert!(matches!(outcome.picker, PickerPass::Skip));
            assert_eq!(
                test_support::phase(&launch),
                Phase::Landed {
                    summon: summon_requested
                }
            );
            assert!(!launch.report_keybind_registration(KeybindRegistration::Failed));
            assert!(launch.consume_open_settings_on_summon());
            assert!(!launch.consume_open_settings_on_summon());
            assert!(!launch.report_keybind_registration(KeybindRegistration::Failed));
            assert!(!launch.report_keybind_registration(KeybindRegistration::Registered));
            assert!(!launch.consume_open_settings_on_summon());
        }

        let mut launch = picker_with_untaken_settings_latch();
        assert!(launch.consume_open_settings_on_summon());
        assert!(!launch.consume_open_settings_on_summon());

        let mut launch = picker_with_untaken_settings_latch();
        assert!(launch.report_keybind_registration(KeybindRegistration::Failed));
        assert!(!launch.consume_open_settings_on_summon());

        let mut launch = picker_with_untaken_settings_latch();
        assert!(!launch.report_keybind_registration(KeybindRegistration::Registered));
        assert!(!launch.consume_open_settings_on_summon());

        let mut launch = Launch::new();
        let outcome = launch.logic(LaunchInput { ..launch_input() });
        assert_eq!(test_support::phase(&launch), Phase::Picker);
        assert!(matches!(
            outcome.effects[1],
            LaunchEffect::FirstSummon {
                cursor_monitor: None
            }
        ));
        assert!(!launch.consume_open_settings_on_summon());
    }

    fn expired_launch() -> Launch {
        let mut launch = begun_splash_launch();
        test_support::set_splash_started(&mut launch, Instant::now() - ms(2000));
        let outcome = launch.logic(LaunchInput { ..launch_input() });
        assert_handoff_effects(&outcome);
        launch
    }

    fn cancelled_launch() -> Launch {
        let mut launch = begun_splash_launch();
        let outcome = launch.logic(LaunchInput {
            keybind_pressed: true,
            ..launch_input()
        });
        assert_handoff_effects(&outcome);
        launch
    }

    fn logo_failed_launch() -> Launch {
        let mut launch = begun_splash_launch();
        let outcome = launch.logic(LaunchInput {
            splash_logo_failed: true,
            ..launch_input()
        });
        assert_handoff_effects(&outcome);
        launch
    }

    #[test]
    fn splash_endings_arm_shadow_one_shot_for_every_end() {
        let mut fresh = Launch::new();
        assert!(!fresh.take_pending_shadow_restore());
        assert!(!fresh.take_pending_shadow_restore());

        let mut begun = begun_splash_launch();
        assert!(!begun.take_pending_shadow_restore());
        assert!(!begun.take_pending_shadow_restore());

        let mut running = begun_splash_launch();
        let outcome = running.logic(LaunchInput { ..launch_input() });
        assert!(matches!(outcome.picker, PickerPass::Skip));
        assert_eq!(test_support::phase(&running), Phase::Splash);
        assert!(!running.take_pending_shadow_restore());
        assert!(!running.take_pending_shadow_restore());

        let mut linux = Launch::new();
        let outcome = linux.logic(LaunchInput { ..launch_input() });
        assert_eq!(test_support::phase(&linux), Phase::Picker);
        assert!(matches!(outcome.picker, PickerPass::OriginalEvents));
        assert!(!linux.take_pending_shadow_restore());
        assert!(!linux.take_pending_shadow_restore());

        for (mut launch, summon_requested) in [
            (expired_launch(), false),
            (cancelled_launch(), true),
            (logo_failed_launch(), false),
        ] {
            assert_eq!(
                test_support::phase(&launch),
                Phase::Waiting { summon_requested }
            );
            assert!(launch.take_pending_shadow_restore());
            assert!(!launch.take_pending_shadow_restore());
        }

        let mut launch = cancelled_launch();
        let outcome = launch.logic(LaunchInput {
            handoff: Some(HandoffProgress::Landed { landed: true }),
            ..launch_input()
        });
        assert!(matches!(outcome.picker, PickerPass::Skip));
        assert_eq!(test_support::phase(&launch), Phase::Landed { summon: true });
        let outcome = launch.logic(LaunchInput { ..launch_input() });
        assert!(matches!(outcome.picker, PickerPass::EmptyEvents));
        assert_eq!(test_support::phase(&launch), Phase::Picker);
        assert!(launch.take_pending_shadow_restore());
        assert!(!launch.take_pending_shadow_restore());

        let outcome = launch.logic(LaunchInput { ..launch_input() });
        assert!(matches!(outcome.picker, PickerPass::OriginalEvents));
        assert!(!launch.take_pending_shadow_restore());
    }

    #[test]
    fn phase_queries_and_ui_gate_match_preserved_table() {
        let mut pending = Launch::new();
        assert_eq!(test_support::phase(&pending), Phase::PendingFirstSummon);
        assert!(!pending.uses_transparent_clear());
        assert_eq!(pending.repaint_delay(), None);
        assert_eq!(pending.placement_target(), None);
        assert!(!pending.awaiting_handoff());
        assert!(matches!(run_ui_pass(&mut pending), LaunchUi::Picker));
        assert_eq!(test_support::phase(&pending), Phase::PendingFirstSummon);

        let mut picker = test_support::picker();
        assert_eq!(test_support::phase(&picker), Phase::Picker);
        assert!(!picker.uses_transparent_clear());
        assert_eq!(picker.repaint_delay(), None);
        assert_eq!(picker.placement_target(), None);
        assert!(!picker.awaiting_handoff());
        assert!(matches!(run_ui_pass(&mut picker), LaunchUi::Picker));
        assert_eq!(test_support::phase(&picker), Phase::Picker);

        let mut launch = begun_splash_launch();
        assert_eq!(test_support::phase(&launch), Phase::Splash);
        assert!(launch.uses_transparent_clear());
        assert_eq!(launch.repaint_delay(), None);
        assert_eq!(launch.placement_target(), None);
        assert!(!launch.awaiting_handoff());
        assert!(matches!(run_ui_pass(&mut launch), LaunchUi::Splash { .. }));
        assert_eq!(test_support::phase(&launch), Phase::Splash);
        assert_eq!(launch.repaint_delay(), Some(ms(16)));
        assert_eq!(launch.placement_target(), None);

        let outcome = launch.logic(LaunchInput {
            cursor_monitor: Some(primary_monitor()),
            ..launch_input()
        });
        assert!(matches!(
            outcome.effects[..],
            [LaunchEffect::PlaceSplash { .. }]
        ));
        assert!(matches!(outcome.picker, PickerPass::Skip));
        assert_eq!(test_support::phase(&launch), Phase::Splash);
        assert_eq!(launch.placement_target(), Some(egui::pos2(785.0, 424.0)));
        assert!(launch.repaint_delay().is_some());

        let outcome = launch.logic(LaunchInput {
            keybind_pressed: true,
            ..launch_input()
        });
        assert_handoff_effects(&outcome);
        assert_eq!(
            test_support::phase(&launch),
            Phase::Waiting {
                summon_requested: true
            }
        );
        assert!(launch.uses_transparent_clear());
        assert_eq!(launch.repaint_delay(), None);
        assert_eq!(launch.placement_target(), None);
        assert!(launch.awaiting_handoff());
        assert!(matches!(run_ui_pass(&mut launch), LaunchUi::Blank));

        let outcome = launch.logic(LaunchInput {
            handoff: Some(HandoffProgress::Landed { landed: true }),
            ..launch_input()
        });
        assert!(outcome.effects.is_empty());
        assert!(matches!(outcome.picker, PickerPass::Skip));
        assert_eq!(test_support::phase(&launch), Phase::Landed { summon: true });
        assert!(!launch.uses_transparent_clear());
        assert_eq!(launch.repaint_delay(), None);
        assert_eq!(launch.placement_target(), None);
        assert!(!launch.awaiting_handoff());
        assert!(matches!(run_ui_pass(&mut launch), LaunchUi::Blank));

        let outcome = launch.logic(LaunchInput { ..launch_input() });
        assert_eq!(outcome.effects.len(), 1);
        assert!(matches!(
            outcome.effects[0],
            LaunchEffect::Summon {
                cursor_monitor: None
            }
        ));
        assert!(matches!(outcome.picker, PickerPass::EmptyEvents));
        assert_eq!(test_support::phase(&launch), Phase::Picker);
        assert!(!launch.uses_transparent_clear());
        assert_eq!(launch.repaint_delay(), None);
        assert_eq!(launch.placement_target(), None);
        assert!(!launch.awaiting_handoff());
        assert!(matches!(run_ui_pass(&mut launch), LaunchUi::Picker));

        let mut launch = waiting_launch(false);
        let outcome = launch.logic(LaunchInput {
            handoff: Some(HandoffProgress::Landed { landed: false }),
            ..launch_input()
        });
        assert!(matches!(outcome.picker, PickerPass::Skip));
        assert_eq!(
            test_support::phase(&launch),
            Phase::Landed { summon: false }
        );
        assert!(!launch.uses_transparent_clear());
        assert!(matches!(run_ui_pass(&mut launch), LaunchUi::Blank));
        let outcome = launch.logic(LaunchInput { ..launch_input() });
        assert!(outcome.effects.is_empty());
        assert!(matches!(outcome.picker, PickerPass::OriginalEvents));
        assert_eq!(test_support::phase(&launch), Phase::Picker);
        assert!(matches!(run_ui_pass(&mut launch), LaunchUi::Picker));
    }
}

#[cfg(test)]
pub(crate) mod test_support {
    use std::time::Instant;

    use super::{Handoff, Launch, LaunchPhase};

    #[derive(Clone, Copy, Debug, Eq, PartialEq)]
    pub(crate) enum Phase {
        PendingFirstSummon,
        Splash,
        Waiting { summon_requested: bool },
        Landed { summon: bool },
        Picker,
    }

    pub(crate) fn picker() -> Launch {
        Launch {
            phase: LaunchPhase::Picker,
            open_settings_on_next_summon: false,
            pending_shadow_restore: false,
        }
    }

    pub(crate) fn set_splash_started(launch: &mut Launch, started: Instant) {
        let LaunchPhase::Splash(state) = &mut launch.phase else {
            panic!("shell is not in the splash phase");
        };
        state.started = Some(started);
    }

    pub(crate) fn phase(launch: &Launch) -> Phase {
        match &launch.phase {
            LaunchPhase::PendingFirstSummon => Phase::PendingFirstSummon,
            LaunchPhase::Splash(_) => Phase::Splash,
            LaunchPhase::Reconciling(Handoff::Waiting { summon_requested }) => Phase::Waiting {
                summon_requested: *summon_requested,
            },
            LaunchPhase::Reconciling(Handoff::Landed { summon }) => {
                Phase::Landed { summon: *summon }
            }
            LaunchPhase::Picker => Phase::Picker,
        }
    }
}
