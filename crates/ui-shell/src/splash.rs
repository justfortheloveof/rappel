//! Pure splash launch timeline policy and launch phase state.

use std::time::{Duration, Instant};

use eframe::egui;
use rappel_core::CursorMonitor;

use crate::splash_logo::SplashLogo;
use crate::viewport_units::ViewportUnits;

const TOTAL_DURATION: Duration = Duration::from_millis(2000);
const FADE_IN_DURATION: Duration = Duration::from_millis(150);
const FADE_OUT_START: Duration = Duration::from_millis(1850);
const FRAME_DELAY: Duration = Duration::from_millis(16);

pub(crate) fn alpha_at(elapsed: Duration) -> f32 {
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

pub(crate) fn repaint_delay(elapsed: Duration) -> Option<Duration> {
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

pub(crate) fn is_expired(elapsed: Duration) -> bool {
    elapsed >= TOTAL_DURATION
}

pub(crate) enum LaunchPhase {
    Picker,
    Splash(SplashState),
    Reconciling { landed: bool, summon: bool },
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum SplashEnd {
    Expired,
    Cancelled,
    LogoFailed,
}

impl SplashEnd {
    pub(crate) fn summons_picker(self) -> bool {
        matches!(self, Self::Cancelled)
    }
}

impl LaunchPhase {
    pub(crate) fn is_splash(&self) -> bool {
        matches!(self, Self::Splash(_))
    }

    pub(crate) fn uses_transparent_clear(&self) -> bool {
        match self {
            Self::Splash(_) => true,
            Self::Reconciling { landed, .. } => !landed,
            Self::Picker => false,
        }
    }
}

#[derive(Clone, Copy)]
enum SplashPlacement {
    Pending,
    Settled { target_scale: Option<f64> },
}

pub(crate) struct SplashState {
    pub(crate) started: Option<Instant>,
    pub(crate) logo: Option<SplashLogo>,
    placement: SplashPlacement,
    pub(crate) placement_target: Option<egui::Pos2>,
    #[cfg(test)]
    logo_input: Option<Vec<u8>>,
}

impl SplashState {
    pub(crate) fn new() -> Self {
        Self {
            started: None,
            logo: None,
            placement: SplashPlacement::Pending,
            placement_target: None,
            #[cfg(test)]
            logo_input: None,
        }
    }

    #[cfg(test)]
    pub(crate) fn set_logo_input(&mut self, svg: &[u8]) {
        self.logo_input = Some(svg.to_vec());
    }

    pub(crate) fn elapsed(&self) -> Option<Duration> {
        self.started.map(|started| started.elapsed())
    }

    pub(crate) fn placement_pending(&self) -> bool {
        matches!(self.placement, SplashPlacement::Pending)
    }

    /// Records the first pass's cursor monitor as the placement target and
    /// logo scale for the rest of the splash.
    pub(crate) fn settle_placement(&mut self, cursor_monitor: Option<CursorMonitor>) {
        self.placement = SplashPlacement::Settled {
            target_scale: cursor_monitor.map(|monitor| monitor.scale_factor),
        };
    }

    /// Loads the logo texture once, after placement is settled.
    pub(crate) fn load_logo(&mut self, ctx: &egui::Context) -> Result<(), String> {
        let scale_factor = self.logo_scale(ctx);
        #[cfg(test)]
        let logo = match &self.logo_input {
            Some(svg) => SplashLogo::load_from_svg(ctx, svg, scale_factor),
            None => SplashLogo::load(ctx, scale_factor),
        };
        #[cfg(not(test))]
        let logo = SplashLogo::load(ctx, scale_factor);
        self.logo = Some(logo?);
        Ok(())
    }

    /// Starts the timeline on the first paint.
    pub(crate) fn start_timeline(&mut self) {
        self.started = Some(Instant::now());
    }

    fn logo_scale(&self, ctx: &egui::Context) -> f64 {
        match self.placement {
            SplashPlacement::Settled {
                target_scale: Some(scale_factor),
            } => scale_factor,
            SplashPlacement::Pending | SplashPlacement::Settled { target_scale: None } => {
                ViewportUnits::from_context(ctx).native_scale()
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::{alpha_at, is_expired, repaint_delay};

    fn ms(millis: u64) -> Duration {
        Duration::from_millis(millis)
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
}
