//! Pure splash launch timeline policy and launch phase state.

use std::time::{Duration, Instant};

use eframe::egui;

use crate::splash_logo::SplashLogo;

const TOTAL_DURATION: Duration = Duration::from_millis(1300);
const FADE_IN_DURATION: Duration = Duration::from_millis(150);
const FADE_OUT_START: Duration = Duration::from_millis(1150);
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
    Reconciling { landed: bool },
}

impl LaunchPhase {
    pub(crate) fn is_splash(&self) -> bool {
        matches!(self, Self::Splash(_))
    }

    pub(crate) fn uses_transparent_clear(&self) -> bool {
        match self {
            Self::Splash(_) => true,
            Self::Reconciling { landed } => !landed,
            Self::Picker => false,
        }
    }
}

pub(crate) struct SplashState {
    pub(crate) started: Option<Instant>,
    pub(crate) logo: Option<SplashLogo>,
}

impl SplashState {
    pub(crate) fn new() -> Self {
        Self {
            started: None,
            logo: None,
        }
    }

    pub(crate) fn elapsed(&self) -> Option<Duration> {
        self.started.map(|started| started.elapsed())
    }

    /// Starts the timeline and loads the logo texture once, on the first paint.
    pub(crate) fn start_painting(&mut self, ctx: &egui::Context) {
        let scale_factor = f64::from(ctx.pixels_per_point());
        self.logo = SplashLogo::load(ctx, scale_factor).ok();
        self.started = Some(Instant::now());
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
        assert_eq!(alpha_at(ms(1150)), 1.0);
        assert!((alpha_at(ms(1225)) - 0.5).abs() < 1e-6);
        assert!((alpha_at(ms(1270)) - 0.2).abs() < 1e-6);
        assert_eq!(alpha_at(ms(1300)), 0.0);
        assert_eq!(alpha_at(ms(1400)), 0.0);
    }

    #[test]
    fn repaint_delay_follows_fade_hold_and_deadline_boundaries() {
        assert_eq!(repaint_delay(ms(0)), Some(ms(16)));
        assert_eq!(repaint_delay(ms(75)), Some(ms(16)));
        assert_eq!(repaint_delay(ms(150)), Some(ms(1000)));
        assert_eq!(repaint_delay(ms(600)), Some(ms(550)));
        assert_eq!(repaint_delay(ms(1150)), Some(ms(16)));
        assert_eq!(repaint_delay(ms(1225)), Some(ms(16)));
        assert_eq!(repaint_delay(ms(1290)), Some(ms(10)));
        assert_eq!(repaint_delay(ms(1300)), None);
        assert_eq!(repaint_delay(ms(1400)), None);
    }

    #[test]
    fn expiry_happens_at_the_total_duration() {
        assert!(!is_expired(ms(0)));
        assert!(!is_expired(ms(1299)));
        assert!(is_expired(ms(1300)));
        assert!(is_expired(ms(1400)));
    }
}
