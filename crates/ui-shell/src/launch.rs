//! The launch lifecycle state machine for the UI shell.
//!
//! Owns the launch phases from the Linux first-frame summon through the
//! Windows splash, the hidden-picker handoff and the settled picker, along
//! with the deferred failed-keybind Settings latch and the one-shot shadow
//! restore request. [`UiShell`](crate::UiShell) carries out the effects
//! [`Launch::logic`] returns through its existing operations, while
//! `Visibility` remains the sole owner of shown/hidden. The timeline helpers
//! are pure functions; the module itself uses the egui context and `Ui` to
//! settle splash placement, load the Logo texture and paint the splash frame.

use std::time::{Duration, Instant};

use eframe::egui;
use rappel_core::{CursorMonitor, KeybindRegistration};

use crate::logo::{Logo, LogoError};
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
    logo: Logo,
    placement: SplashPlacement,
}

enum SplashPlacement {
    Pending,
    Settled(Option<SplashAnchor>),
}

struct SplashAnchor {
    target_scale: f64,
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
            logo: Logo::new(),
            placement: SplashPlacement::Pending,
        }
    }

    fn placement_pending(&self) -> bool {
        matches!(self.placement, SplashPlacement::Pending)
    }

    fn logo_scale(&self, ctx: &egui::Context, cursor_monitor: Option<CursorMonitor>) -> f64 {
        let target_scale = match &self.placement {
            SplashPlacement::Settled(Some(anchor)) => Some(anchor.target_scale),
            SplashPlacement::Pending => cursor_monitor.map(|monitor| monitor.scale_factor),
            SplashPlacement::Settled(None) => None,
        };
        target_scale.unwrap_or_else(|| ViewportUnits::from_context(ctx).native_scale())
    }

    /// Settles the first pass's cursor monitor as the placement anchor and
    /// Logo scale for the rest of the splash. The Logo texture is ensured
    /// before placement is recorded so a failure queues no position command.
    fn settle_placement(
        &mut self,
        ctx: &egui::Context,
        cursor_monitor: Option<CursorMonitor>,
    ) -> Result<(), LogoError> {
        let scale_factor = self.logo_scale(ctx, cursor_monitor);
        self.logo
            .ensure_texture(ctx, Logo::logical_size(), scale_factor)?;
        self.placement = match cursor_monitor {
            Some(monitor) => {
                let target_scale = monitor.scale_factor;
                let target = place_splash_on_cursor_monitor(ctx, monitor);
                SplashPlacement::Settled(Some(SplashAnchor {
                    target_scale,
                    target,
                }))
            }
            None => SplashPlacement::Settled(None),
        };
        Ok(())
    }
}

/// Centers the splash at the canonical Logo logical size multiplied by the
/// cursor monitor's scale in that monitor's work area.
fn place_splash_on_cursor_monitor(
    ctx: &egui::Context,
    cursor_monitor: CursorMonitor,
) -> egui::Pos2 {
    let units = ViewportUnits::from_context(ctx);
    let scale_factor = cursor_monitor.scale_factor;
    let [logical_width, logical_height] = Logo::logical_size();
    let size = rappel_core::Size {
        width: f64::from(logical_width) * scale_factor,
        height: f64::from(logical_height) * scale_factor,
    };
    crate::send_placement(ctx, units, cursor_monitor.work_area, size)
}

pub(crate) struct LaunchInput {
    pub(crate) keybind_pressed: bool,
    pub(crate) tray_clicked: bool,
    pub(crate) cursor_monitor: Option<CursorMonitor>,
    pub(crate) handoff: Option<HandoffProgress>,
}

pub(crate) enum HandoffProgress {
    StillWaiting,
    Landed { landed: bool },
}

pub(crate) struct LaunchOutcome {
    pub(crate) effects: Vec<LaunchEffect>,
    pub(crate) picker: PickerPass,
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
    /// Splash entry: request hidden with no viewport command.
    RequestHide,
    /// Hidden handoff: Visible(false), close picker window, clear query under Always.
    HideViewport,
    /// Stored Window size + expected watch, minimum inner size, WindowLevel Normal, apply scale, close Settings.
    ReconfigureHiddenPicker,
    /// Failed keybind registration in PendingFirstSummon/Picker: open Settings immediately.
    OpenSettings,
}

pub(crate) enum LaunchUi {
    PaintedSplash,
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

    pub(crate) fn begin_splash(&mut self) -> LaunchEffect {
        self.phase = LaunchPhase::Splash(SplashState::new());
        LaunchEffect::RequestHide
    }

    pub(crate) fn logic(&mut self, ctx: &egui::Context, input: LaunchInput) -> LaunchOutcome {
        if matches!(self.phase, LaunchPhase::PendingFirstSummon) {
            self.phase = LaunchPhase::Picker;
            return LaunchOutcome {
                effects: vec![
                    LaunchEffect::ApplyInterfaceScale,
                    LaunchEffect::FirstSummon {
                        cursor_monitor: input.cursor_monitor,
                    },
                ],
                picker: PickerPass::OriginalEvents,
            };
        }

        let pending_summon_request = match &self.phase {
            LaunchPhase::Reconciling(Handoff::Waiting { summon_requested }) => {
                Some(*summon_requested)
            }
            _ => None,
        };
        if let Some(summon_requested) = pending_summon_request {
            if let Some(HandoffProgress::Landed { landed }) = input.handoff {
                self.phase = LaunchPhase::Reconciling(Handoff::Landed {
                    summon: landed && summon_requested,
                });
            }
            return LaunchOutcome {
                effects: Vec::new(),
                picker: PickerPass::Skip,
            };
        }

        let landed_summon = match &self.phase {
            LaunchPhase::Reconciling(Handoff::Landed { summon }) => Some(*summon),
            _ => None,
        };
        if let Some(summon) = landed_summon {
            self.phase = LaunchPhase::Picker;
            return if summon {
                LaunchOutcome {
                    effects: vec![LaunchEffect::Summon {
                        cursor_monitor: input.cursor_monitor,
                    }],
                    picker: PickerPass::EmptyEvents,
                }
            } else {
                LaunchOutcome {
                    effects: Vec::new(),
                    picker: PickerPass::OriginalEvents,
                }
            };
        }

        if matches!(self.phase, LaunchPhase::Picker) {
            return LaunchOutcome {
                effects: Vec::new(),
                picker: PickerPass::OriginalEvents,
            };
        }

        let splash_end = {
            let LaunchPhase::Splash(state) = &mut self.phase else {
                return LaunchOutcome {
                    effects: Vec::new(),
                    picker: PickerPass::Skip,
                };
            };
            if input.keybind_pressed || input.tray_clicked {
                Some(SplashEnd::Cancelled)
            } else {
                let mut end = None;
                if state.placement_pending()
                    && state.settle_placement(ctx, input.cursor_monitor).is_err()
                {
                    end = Some(SplashEnd::LogoFailed);
                }
                if end.is_none()
                    && state
                        .started
                        .is_some_and(|started| is_expired(started.elapsed()))
                {
                    end = Some(SplashEnd::Expired);
                }
                end
            }
        };
        if let Some(end) = splash_end {
            return self.finish_splash(end);
        }
        LaunchOutcome {
            effects: Vec::new(),
            picker: PickerPass::Skip,
        }
    }

    pub(crate) fn ui(&mut self, ui: &mut egui::Ui) -> LaunchUi {
        match &mut self.phase {
            LaunchPhase::Splash(state) => {
                let elapsed = match state.started {
                    Some(started) => started.elapsed(),
                    None => {
                        state.started = Some(Instant::now());
                        Duration::ZERO
                    }
                };
                let opacity = alpha_at(elapsed);
                let [logical_width, logical_height] = Logo::logical_size();
                let rect = egui::Rect::from_min_size(
                    ui.max_rect().min,
                    egui::vec2(logical_width, logical_height),
                );
                state.logo.paint(ui.painter(), rect, opacity);
                LaunchUi::PaintedSplash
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

    pub(crate) fn report_keybind_registration(
        &mut self,
        registration: KeybindRegistration,
    ) -> Option<LaunchEffect> {
        match registration {
            KeybindRegistration::Failed => {
                if matches!(
                    self.phase,
                    LaunchPhase::PendingFirstSummon | LaunchPhase::Picker
                ) {
                    self.open_settings_on_next_summon = false;
                    Some(LaunchEffect::OpenSettings)
                } else {
                    self.open_settings_on_next_summon = true;
                    None
                }
            }
            KeybindRegistration::Registered => {
                self.open_settings_on_next_summon = false;
                None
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
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::time::{Duration, Instant};

    use eframe::egui;

    use rappel_core::{CursorMonitor, KeybindRegistration, WorkArea};

    use crate::logo::{Logo, LogoError};
    use crate::tests::harness::{RecordingSubscriber, recording_logo};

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
        assert!(matches!(launch.begin_splash(), LaunchEffect::RequestHide));
        launch
    }

    fn splash_with_working_logo() -> Launch {
        let mut launch = begun_splash_launch();
        let (logo, _requests) = recording_logo();
        test_support::install_splash_logo(&mut launch, logo);
        launch
    }

    fn waiting_launch(summon_requested: bool) -> Launch {
        let mut launch = if summon_requested {
            begun_splash_launch()
        } else {
            let mut launch = splash_with_working_logo();
            test_support::set_splash_started(&mut launch, Instant::now() - ms(2000));
            launch
        };
        let ctx = egui::Context::default();
        let outcome = launch.logic(
            &ctx,
            LaunchInput {
                keybind_pressed: summon_requested,
                ..launch_input()
            },
        );
        assert!(matches!(outcome.picker, PickerPass::Skip));
        assert_eq!(
            test_support::phase(&launch),
            Phase::Waiting { summon_requested }
        );
        launch
    }

    fn picker_with_untaken_settings_latch() -> Launch {
        let mut launch = waiting_launch(true);
        assert!(
            launch
                .report_keybind_registration(KeybindRegistration::Failed)
                .is_none()
        );
        let ctx = egui::Context::default();
        let outcome = launch.logic(
            &ctx,
            LaunchInput {
                handoff: Some(HandoffProgress::Landed { landed: true }),
                ..launch_input()
            },
        );
        assert!(matches!(outcome.picker, PickerPass::Skip));
        let outcome = launch.logic(&ctx, LaunchInput { ..launch_input() });
        assert!(matches!(outcome.picker, PickerPass::EmptyEvents));
        assert_eq!(test_support::phase(&launch), Phase::Picker);
        launch
    }

    fn viewport_commands(ctx: &egui::Context) -> Vec<egui::ViewportCommand> {
        ctx.viewport(|viewport| viewport.commands.clone())
    }

    fn seed_pixels_per_point(ctx: &egui::Context, pixels_per_point: f32) {
        ctx.input_mut(|input| {
            let info = input
                .raw
                .viewports
                .get_mut(&egui::ViewportId::ROOT)
                .expect("the headless root viewport");
            info.native_pixels_per_point = Some(pixels_per_point);
            input.pixels_per_point = pixels_per_point;
        });
    }

    fn run_ui_pass(launch: &mut Launch) -> LaunchUi {
        let ctx = egui::Context::default();
        let mut result = None;
        let output = ctx.run_ui(egui::RawInput::default(), |ui| {
            result = Some(launch.ui(ui));
        });
        output.drop_without_applying_deltas();
        let Some(result) = result else {
            panic!("launch.ui did not run");
        };
        result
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
        let ctx = egui::Context::default();
        let cursor_monitor = primary_monitor();

        let outcome = launch.logic(
            &ctx,
            LaunchInput {
                keybind_pressed: true,
                tray_clicked: true,
                cursor_monitor: Some(cursor_monitor),
                handoff: None,
            },
        );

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

        let outcome = launch.logic(
            &ctx,
            LaunchInput {
                keybind_pressed: true,
                tray_clicked: true,
                cursor_monitor: Some(cursor_monitor),
                handoff: None,
            },
        );
        assert!(outcome.effects.is_empty());
        assert!(matches!(outcome.picker, PickerPass::OriginalEvents));
        assert_eq!(test_support::phase(&launch), Phase::Picker);
    }

    #[test]
    fn begin_splash_requests_hide_resets_phase_and_keeps_latches() {
        let mut fresh = Launch::new();
        assert!(matches!(fresh.begin_splash(), LaunchEffect::RequestHide));
        assert_eq!(test_support::phase(&fresh), Phase::Splash);
        assert!(fresh.uses_transparent_clear());
        assert_eq!(fresh.repaint_delay(), None);
        assert_eq!(fresh.placement_target(), None);
        assert!(!fresh.take_pending_shadow_restore());
        assert!(!fresh.take_pending_shadow_restore());

        // Re-entering splash discards a running splash timeline.
        test_support::set_splash_started(&mut fresh, Instant::now());
        assert!(fresh.repaint_delay().is_some());
        assert!(matches!(fresh.begin_splash(), LaunchEffect::RequestHide));
        assert_eq!(test_support::phase(&fresh), Phase::Splash);
        assert_eq!(fresh.repaint_delay(), None);
        assert_eq!(fresh.placement_target(), None);

        // A deferred prior to re-entry stays set while the shadow latch is
        // still clear.
        let mut launch = begun_splash_launch();
        assert!(
            launch
                .report_keybind_registration(KeybindRegistration::Failed)
                .is_none()
        );
        assert!(matches!(launch.begin_splash(), LaunchEffect::RequestHide));
        assert_eq!(test_support::phase(&launch), Phase::Splash);
        assert_eq!(launch.repaint_delay(), None);
        assert_eq!(launch.placement_target(), None);
        assert!(!launch.take_pending_shadow_restore());
        assert!(launch.consume_open_settings_on_summon());
        assert!(!launch.consume_open_settings_on_summon());

        // A Picker phase with both latches set keeps both across begin_splash.
        let mut launch = picker_with_untaken_settings_latch();
        assert!(matches!(launch.begin_splash(), LaunchEffect::RequestHide));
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
        assert!(matches!(launch.begin_splash(), LaunchEffect::RequestHide));
        assert_eq!(test_support::phase(&launch), Phase::Splash);
        assert!(!launch.take_pending_shadow_restore());
        assert!(!launch.consume_open_settings_on_summon());
    }

    #[test]
    fn splash_cancellation_wins_before_placement_logo_and_expiry_and_ends_once() {
        for (keybind_pressed, tray_clicked) in [(true, false), (false, true), (true, true)] {
            let (logo, requests) = recording_logo();
            let mut launch = begun_splash_launch();
            test_support::install_splash_logo(&mut launch, logo);
            test_support::set_splash_started(&mut launch, Instant::now() - ms(2000));
            let ctx = egui::Context::default();

            let outcome = launch.logic(
                &ctx,
                LaunchInput {
                    keybind_pressed,
                    tray_clicked,
                    cursor_monitor: Some(primary_monitor()),
                    handoff: None,
                },
            );

            assert_handoff_effects(&outcome);
            assert_eq!(
                test_support::phase(&launch),
                Phase::Waiting {
                    summon_requested: true
                }
            );
            assert!(requests.lock().unwrap().is_empty());
            assert!(viewport_commands(&ctx).is_empty());
            assert!(launch.take_pending_shadow_restore());
            assert!(!launch.take_pending_shadow_restore());

            let outcome = launch.logic(
                &ctx,
                LaunchInput {
                    handoff: Some(HandoffProgress::StillWaiting),
                    ..launch_input()
                },
            );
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
        let (logo, requests) = recording_logo();
        let mut launch = begun_splash_launch();
        test_support::install_splash_logo(&mut launch, logo);
        let ctx = egui::Context::default();
        seed_pixels_per_point(&ctx, 2.0);
        let target_monitor = monitor(1.25, 1000.0, 600.0);

        let outcome = launch.logic(
            &ctx,
            LaunchInput {
                cursor_monitor: Some(target_monitor),
                ..launch_input()
            },
        );

        assert!(outcome.effects.is_empty());
        assert!(matches!(outcome.picker, PickerPass::Skip));
        assert_eq!(test_support::phase(&launch), Phase::Splash);
        assert_eq!(*requests.lock().unwrap(), vec![[438, 230]]);
        let target = egui::pos2(140.625, 92.5);
        assert_eq!(launch.placement_target(), Some(target));
        assert_eq!(
            viewport_commands(&ctx),
            vec![egui::ViewportCommand::OuterPosition(target)]
        );

        let second = egui::Context::default();
        seed_pixels_per_point(&second, 1.0);
        let outcome = launch.logic(
            &second,
            LaunchInput {
                cursor_monitor: Some(monitor(2.0, 1920.0, 1080.0)),
                ..launch_input()
            },
        );
        assert!(outcome.effects.is_empty());
        assert!(matches!(outcome.picker, PickerPass::Skip));
        assert_eq!(test_support::phase(&launch), Phase::Splash);
        assert!(viewport_commands(&second).is_empty());
        assert_eq!(*requests.lock().unwrap(), vec![[438, 230]]);
        assert_eq!(launch.placement_target(), Some(target));

        let third = egui::Context::default();
        let outcome = launch.logic(
            &third,
            LaunchInput {
                keybind_pressed: true,
                ..launch_input()
            },
        );
        assert_handoff_effects(&outcome);
        assert_eq!(
            test_support::phase(&launch),
            Phase::Waiting {
                summon_requested: true
            }
        );
        assert_eq!(launch.placement_target(), None);

        let (logo, requests) = recording_logo();
        let mut launch = begun_splash_launch();
        test_support::install_splash_logo(&mut launch, logo);
        let ctx = egui::Context::default();
        seed_pixels_per_point(&ctx, 1.5);

        let outcome = launch.logic(&ctx, LaunchInput { ..launch_input() });

        assert!(outcome.effects.is_empty());
        assert!(matches!(outcome.picker, PickerPass::Skip));
        assert_eq!(test_support::phase(&launch), Phase::Splash);
        assert_eq!(*requests.lock().unwrap(), vec![[525, 276]]);
        assert_eq!(launch.placement_target(), None);
        assert!(viewport_commands(&ctx).is_empty());

        let second = egui::Context::default();
        seed_pixels_per_point(&second, 1.0);
        let outcome = launch.logic(
            &second,
            LaunchInput {
                cursor_monitor: Some(monitor(1.0, 1920.0, 1080.0)),
                ..launch_input()
            },
        );
        assert!(outcome.effects.is_empty());
        assert!(matches!(outcome.picker, PickerPass::Skip));
        assert_eq!(test_support::phase(&launch), Phase::Splash);
        assert!(viewport_commands(&second).is_empty());
        assert_eq!(*requests.lock().unwrap(), vec![[525, 276]]);
        assert_eq!(launch.placement_target(), None);
    }

    #[test]
    fn splash_logo_failure_ends_hidden_handoff_without_retry_and_wins_over_expiry() {
        let attempts = Arc::new(AtomicUsize::new(0));
        let counted = Arc::clone(&attempts);
        let logo = Logo::with_loader(move |_, _| {
            counted.fetch_add(1, Ordering::SeqCst);
            Err(LogoError::LoadFailed("cannot rasterize".to_owned()))
        });
        let mut launch = begun_splash_launch();
        test_support::install_splash_logo(&mut launch, logo);
        test_support::set_splash_started(&mut launch, Instant::now() - ms(2000));
        let ctx = egui::Context::default();
        let (subscriber, messages) = RecordingSubscriber::new();

        let outcome = tracing::subscriber::with_default(subscriber, || {
            launch.logic(
                &ctx,
                LaunchInput {
                    cursor_monitor: Some(primary_monitor()),
                    ..launch_input()
                },
            )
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
        assert!(
            viewport_commands(&ctx).is_empty(),
            "a failed Logo must not queue splash placement"
        );
        assert_eq!(attempts.load(Ordering::SeqCst), 1);
        {
            let messages = messages.lock().unwrap();
            assert_eq!(
                messages.len(),
                1,
                "the failure should log once: {messages:?}"
            );
            assert_eq!(messages[0], "could not load the Logo: cannot rasterize");
        }

        let outcome = launch.logic(
            &ctx,
            LaunchInput {
                handoff: Some(HandoffProgress::StillWaiting),
                ..launch_input()
            },
        );
        assert!(outcome.effects.is_empty());
        assert!(matches!(outcome.picker, PickerPass::Skip));
        assert_eq!(attempts.load(Ordering::SeqCst), 1);
        assert_eq!(messages.lock().unwrap().len(), 1);
    }

    #[test]
    fn splash_expiry_only_after_timeline_started_and_ends_expired() {
        let mut launch = splash_with_working_logo();
        let ctx = egui::Context::default();

        let outcome = launch.logic(&ctx, LaunchInput { ..launch_input() });
        assert!(outcome.effects.is_empty());
        assert!(matches!(outcome.picker, PickerPass::Skip));
        assert_eq!(test_support::phase(&launch), Phase::Splash);
        assert_eq!(launch.repaint_delay(), None);

        let outcome = launch.logic(&ctx, LaunchInput { ..launch_input() });
        assert!(outcome.effects.is_empty());
        assert!(matches!(outcome.picker, PickerPass::Skip));
        assert_eq!(test_support::phase(&launch), Phase::Splash);

        test_support::set_splash_started(&mut launch, Instant::now() - ms(600));
        let outcome = launch.logic(&ctx, LaunchInput { ..launch_input() });
        assert!(outcome.effects.is_empty());
        assert!(matches!(outcome.picker, PickerPass::Skip));
        assert_eq!(test_support::phase(&launch), Phase::Splash);

        test_support::set_splash_started(&mut launch, Instant::now() - ms(2000));
        let outcome = launch.logic(&ctx, LaunchInput { ..launch_input() });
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
        let ctx = egui::Context::default();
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

                let outcome = launch.logic(
                    &ctx,
                    LaunchInput {
                        keybind_pressed: true,
                        tray_clicked: true,
                        cursor_monitor: Some(primary_monitor()),
                        handoff: Some(HandoffProgress::StillWaiting),
                    },
                );
                assert!(outcome.effects.is_empty());
                assert!(matches!(outcome.picker, PickerPass::Skip));
                assert_eq!(
                    test_support::phase(&launch),
                    Phase::Waiting { summon_requested }
                );
                assert!(launch.awaiting_handoff());

                let outcome = launch.logic(
                    &ctx,
                    LaunchInput {
                        handoff: Some(HandoffProgress::Landed { landed }),
                        ..launch_input()
                    },
                );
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
                let outcome = launch.logic(
                    &ctx,
                    LaunchInput {
                        cursor_monitor: Some(monitor),
                        ..launch_input()
                    },
                );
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
        assert!(matches!(
            launch.report_keybind_registration(KeybindRegistration::Failed),
            Some(LaunchEffect::OpenSettings)
        ));
        assert!(!launch.consume_open_settings_on_summon());
        assert!(
            launch
                .report_keybind_registration(KeybindRegistration::Registered)
                .is_none()
        );
        assert!(!launch.consume_open_settings_on_summon());

        let mut launch = test_support::picker();
        assert!(matches!(
            launch.report_keybind_registration(KeybindRegistration::Failed),
            Some(LaunchEffect::OpenSettings)
        ));
        assert!(!launch.consume_open_settings_on_summon());
        assert!(
            launch
                .report_keybind_registration(KeybindRegistration::Registered)
                .is_none()
        );
        assert!(!launch.consume_open_settings_on_summon());

        let mut launch = begun_splash_launch();
        assert!(
            launch
                .report_keybind_registration(KeybindRegistration::Failed)
                .is_none()
        );
        assert!(launch.consume_open_settings_on_summon());
        assert!(!launch.consume_open_settings_on_summon());
        assert!(
            launch
                .report_keybind_registration(KeybindRegistration::Failed)
                .is_none()
        );
        assert!(
            launch
                .report_keybind_registration(KeybindRegistration::Registered)
                .is_none()
        );
        assert!(!launch.consume_open_settings_on_summon());

        for summon_requested in [false, true] {
            let mut launch = waiting_launch(summon_requested);
            assert!(
                launch
                    .report_keybind_registration(KeybindRegistration::Failed)
                    .is_none()
            );
            assert!(launch.consume_open_settings_on_summon());
            assert!(!launch.consume_open_settings_on_summon());
            assert!(
                launch
                    .report_keybind_registration(KeybindRegistration::Failed)
                    .is_none()
            );
            assert!(
                launch
                    .report_keybind_registration(KeybindRegistration::Registered)
                    .is_none()
            );
            assert!(!launch.consume_open_settings_on_summon());
        }

        let ctx = egui::Context::default();
        for summon_requested in [false, true] {
            let mut launch = waiting_launch(summon_requested);
            let outcome = launch.logic(
                &ctx,
                LaunchInput {
                    handoff: Some(HandoffProgress::Landed { landed: true }),
                    ..launch_input()
                },
            );
            assert!(matches!(outcome.picker, PickerPass::Skip));
            assert_eq!(
                test_support::phase(&launch),
                Phase::Landed {
                    summon: summon_requested
                }
            );
            assert!(
                launch
                    .report_keybind_registration(KeybindRegistration::Failed)
                    .is_none()
            );
            assert!(launch.consume_open_settings_on_summon());
            assert!(!launch.consume_open_settings_on_summon());
            assert!(
                launch
                    .report_keybind_registration(KeybindRegistration::Failed)
                    .is_none()
            );
            assert!(
                launch
                    .report_keybind_registration(KeybindRegistration::Registered)
                    .is_none()
            );
            assert!(!launch.consume_open_settings_on_summon());
        }

        let mut launch = picker_with_untaken_settings_latch();
        assert!(launch.consume_open_settings_on_summon());
        assert!(!launch.consume_open_settings_on_summon());

        let mut launch = picker_with_untaken_settings_latch();
        assert!(matches!(
            launch.report_keybind_registration(KeybindRegistration::Failed),
            Some(LaunchEffect::OpenSettings)
        ));
        assert!(!launch.consume_open_settings_on_summon());

        let mut launch = picker_with_untaken_settings_latch();
        assert!(
            launch
                .report_keybind_registration(KeybindRegistration::Registered)
                .is_none()
        );
        assert!(!launch.consume_open_settings_on_summon());

        let mut launch = Launch::new();
        let outcome = launch.logic(&ctx, LaunchInput { ..launch_input() });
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
        let mut launch = splash_with_working_logo();
        test_support::set_splash_started(&mut launch, Instant::now() - ms(2000));
        let ctx = egui::Context::default();
        let outcome = launch.logic(&ctx, LaunchInput { ..launch_input() });
        assert_handoff_effects(&outcome);
        launch
    }

    fn cancelled_launch() -> Launch {
        let mut launch = begun_splash_launch();
        let ctx = egui::Context::default();
        let outcome = launch.logic(
            &ctx,
            LaunchInput {
                keybind_pressed: true,
                ..launch_input()
            },
        );
        assert_handoff_effects(&outcome);
        launch
    }

    fn logo_failed_launch() -> Launch {
        let mut launch = begun_splash_launch();
        let logo =
            Logo::with_loader(|_, _| Err(LogoError::LoadFailed("cannot rasterize".to_owned())));
        test_support::install_splash_logo(&mut launch, logo);
        let ctx = egui::Context::default();
        let outcome = launch.logic(&ctx, LaunchInput { ..launch_input() });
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

        let mut running = splash_with_working_logo();
        let ctx = egui::Context::default();
        let outcome = running.logic(&ctx, LaunchInput { ..launch_input() });
        assert!(matches!(outcome.picker, PickerPass::Skip));
        assert_eq!(test_support::phase(&running), Phase::Splash);
        assert!(!running.take_pending_shadow_restore());
        assert!(!running.take_pending_shadow_restore());

        let mut linux = Launch::new();
        let outcome = linux.logic(&ctx, LaunchInput { ..launch_input() });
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
        let outcome = launch.logic(
            &ctx,
            LaunchInput {
                handoff: Some(HandoffProgress::Landed { landed: true }),
                ..launch_input()
            },
        );
        assert!(matches!(outcome.picker, PickerPass::Skip));
        assert_eq!(test_support::phase(&launch), Phase::Landed { summon: true });
        let outcome = launch.logic(&ctx, LaunchInput { ..launch_input() });
        assert!(matches!(outcome.picker, PickerPass::EmptyEvents));
        assert_eq!(test_support::phase(&launch), Phase::Picker);
        assert!(launch.take_pending_shadow_restore());
        assert!(!launch.take_pending_shadow_restore());

        let outcome = launch.logic(&ctx, LaunchInput { ..launch_input() });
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

        let mut launch = splash_with_working_logo();
        assert_eq!(test_support::phase(&launch), Phase::Splash);
        assert!(launch.uses_transparent_clear());
        assert_eq!(launch.repaint_delay(), None);
        assert_eq!(launch.placement_target(), None);
        assert!(!launch.awaiting_handoff());
        assert!(matches!(run_ui_pass(&mut launch), LaunchUi::PaintedSplash));
        assert_eq!(test_support::phase(&launch), Phase::Splash);
        assert_eq!(launch.repaint_delay(), Some(ms(16)));
        assert_eq!(launch.placement_target(), None);

        let ctx = egui::Context::default();
        let outcome = launch.logic(
            &ctx,
            LaunchInput {
                cursor_monitor: Some(primary_monitor()),
                ..launch_input()
            },
        );
        assert!(outcome.effects.is_empty());
        assert!(matches!(outcome.picker, PickerPass::Skip));
        assert_eq!(test_support::phase(&launch), Phase::Splash);
        assert_eq!(launch.placement_target(), Some(egui::pos2(785.0, 424.0)));
        assert!(launch.repaint_delay().is_some());

        let outcome = launch.logic(
            &ctx,
            LaunchInput {
                keybind_pressed: true,
                ..launch_input()
            },
        );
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

        let outcome = launch.logic(
            &ctx,
            LaunchInput {
                handoff: Some(HandoffProgress::Landed { landed: true }),
                ..launch_input()
            },
        );
        assert!(outcome.effects.is_empty());
        assert!(matches!(outcome.picker, PickerPass::Skip));
        assert_eq!(test_support::phase(&launch), Phase::Landed { summon: true });
        assert!(!launch.uses_transparent_clear());
        assert_eq!(launch.repaint_delay(), None);
        assert_eq!(launch.placement_target(), None);
        assert!(!launch.awaiting_handoff());
        assert!(matches!(run_ui_pass(&mut launch), LaunchUi::Blank));

        let outcome = launch.logic(&ctx, LaunchInput { ..launch_input() });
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
        let outcome = launch.logic(
            &egui::Context::default(),
            LaunchInput {
                handoff: Some(HandoffProgress::Landed { landed: false }),
                ..launch_input()
            },
        );
        assert!(matches!(outcome.picker, PickerPass::Skip));
        assert_eq!(
            test_support::phase(&launch),
            Phase::Landed { summon: false }
        );
        assert!(!launch.uses_transparent_clear());
        assert!(matches!(run_ui_pass(&mut launch), LaunchUi::Blank));
        let outcome = launch.logic(&egui::Context::default(), LaunchInput { ..launch_input() });
        assert!(outcome.effects.is_empty());
        assert!(matches!(outcome.picker, PickerPass::OriginalEvents));
        assert_eq!(test_support::phase(&launch), Phase::Picker);
        assert!(matches!(run_ui_pass(&mut launch), LaunchUi::Picker));
    }
}

#[cfg(test)]
pub(crate) mod test_support {
    use std::time::Instant;

    use crate::logo::Logo;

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

    pub(crate) fn install_splash_logo(launch: &mut Launch, logo: Logo) {
        let LaunchPhase::Splash(state) = &mut launch.phase else {
            panic!("shell is not in the splash phase");
        };
        state.logo = logo;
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
