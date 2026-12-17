//! Tells a user resize apart from a resize Rappel asked for.
//!
//! eframe's first frame can report the monitor size rather than the window,
//! and a requested resize lands some frames after it is sent. Both quirks stay
//! here so the shell only hears about sizes the user chose.

use rappel_core::{WINDOW_HEIGHT_RANGE, WINDOW_WIDTH_RANGE, WindowSize};

/// Frames seen before the viewport size is trusted without a native rect.
const SETTLE_FRAMES: u8 = 2;

#[derive(Debug, Default)]
pub(crate) struct WindowSizeWatch {
    baseline: Option<WindowSize>,
    expected: Option<ExpectedSize>,
    expected_landed: bool,
    frames_seen: u8,
}

impl WindowSizeWatch {
    /// Records a resize the shell requested, so it is not reported back.
    pub(crate) fn expect(&mut self, size: WindowSize) {
        self.baseline = Some(size);
        self.expected = Some(ExpectedSize::new(size));
        self.expected_landed = false;
    }

    /// True while a requested size is still expected to land.
    pub(crate) fn waiting_for_expected_size(&self) -> bool {
        self.expected.is_some()
    }

    /// True when the last expected size ended its wait by matching the
    /// observed size rather than giving up.
    pub(crate) fn expected_landed(&self) -> bool {
        self.expected_landed
    }

    /// Feeds one frame's inner-rect and viewport-fallback extents, both in
    /// native logical pixels, and returns a resize the user made, if any.
    pub(crate) fn observe(
        &mut self,
        native: Option<[f32; 2]>,
        viewport: [f32; 2],
    ) -> Option<WindowSize> {
        let settled = native.is_some() || self.frames_seen >= SETTLE_FRAMES;
        self.frames_seen = self.frames_seen.saturating_add(1);
        if !settled {
            return None;
        }
        let observed = rounded_window_size(native.unwrap_or(viewport))?;
        if let Some(expected) = self.expected.take() {
            self.expected_landed = observed == expected.size;
            self.expected = expected.after(observed);
            return None;
        }
        let size = clamped_window_size(observed);
        match self.baseline.replace(size) {
            Some(baseline) if baseline != size => Some(size),
            _ => None,
        }
    }
}

/// A requested size, held until the native size catches up.
#[derive(Clone, Copy, Debug)]
struct ExpectedSize {
    size: WindowSize,
    frames_left: u8,
}

impl ExpectedSize {
    /// Frames to wait for the viewport command before giving up.
    const WAIT_FRAMES: u8 = 60;

    fn new(size: WindowSize) -> Self {
        Self {
            size,
            frames_left: Self::WAIT_FRAMES,
        }
    }

    /// The wait still running after `observed`: none once it landed or the
    /// last frame was spent.
    fn after(self, observed: WindowSize) -> Option<Self> {
        (observed != self.size && self.frames_left > 1).then(|| Self {
            frames_left: self.frames_left - 1,
            ..self
        })
    }
}

/// Rounds a positive native logical pixel size to whole pixels.
fn rounded_window_size([width, height]: [f32; 2]) -> Option<WindowSize> {
    if width <= 0.0 || height <= 0.0 {
        return None;
    }
    Some(WindowSize {
        width: width.round() as u32,
        height: height.round() as u32,
    })
}

/// Clamps a window size up to the smallest window.
fn clamped_window_size(size: WindowSize) -> WindowSize {
    WindowSize {
        width: size.width.max(*WINDOW_WIDTH_RANGE.start()),
        height: size.height.max(*WINDOW_HEIGHT_RANGE.start()),
    }
}

#[cfg(test)]
mod tests {
    use rappel_core::WindowSize;

    use super::WindowSizeWatch;
    use crate::viewport_units::ViewportUnits;

    const MONITOR: [f32; 2] = [1920.0, 1080.0];

    fn size(width: u32, height: u32) -> WindowSize {
        WindowSize { width, height }
    }

    fn settled_at(native: [f32; 2]) -> WindowSizeWatch {
        let mut watch = WindowSizeWatch::default();
        assert_eq!(watch.observe(Some(native), MONITOR), None);
        watch
    }

    #[test]
    fn nothing_is_reported_before_a_native_rect_or_two_frames() {
        let mut watch = WindowSizeWatch::default();
        assert_eq!(watch.observe(None, MONITOR), None);
        assert_eq!(watch.observe(None, [900.0, 700.0]), None);

        // The third frame settles on the viewport, so the first two sizes
        // never became the baseline.
        assert_eq!(watch.observe(None, [800.0, 600.0]), None);
        assert_eq!(watch.observe(None, [900.0, 700.0]), Some(size(900, 700)));
    }

    #[test]
    fn a_native_rect_settles_on_the_first_frame_and_wins_over_the_viewport() {
        let mut watch = WindowSizeWatch::default();
        assert_eq!(watch.observe(Some([800.0, 600.0]), MONITOR), None);
        assert_eq!(
            watch.observe(Some([900.0, 600.0]), MONITOR),
            Some(size(900, 600))
        );
    }

    #[test]
    fn the_first_settled_size_sets_the_baseline_and_is_not_reported() {
        let mut watch = settled_at([800.0, 600.0]);
        assert_eq!(watch.observe(Some([800.0, 600.0]), MONITOR), None);
        assert_eq!(watch.observe(Some([800.4, 599.6]), MONITOR), None);
    }

    #[test]
    fn a_change_is_reported_once() {
        let mut watch = settled_at([800.0, 600.0]);
        assert_eq!(
            watch.observe(Some([900.0, 650.0]), MONITOR),
            Some(size(900, 650))
        );
        assert_eq!(watch.observe(Some([900.0, 650.0]), MONITOR), None);
    }

    #[test]
    fn an_expected_size_is_swallowed_until_it_lands() {
        let mut watch = settled_at([800.0, 600.0]);
        watch.expect(size(1000, 700));

        assert_eq!(watch.observe(Some([800.0, 600.0]), MONITOR), None);
        assert_eq!(watch.observe(Some([800.0, 600.0]), MONITOR), None);
        assert_eq!(watch.observe(Some([1000.0, 700.0]), MONITOR), None);
        assert_eq!(watch.observe(Some([1000.0, 700.0]), MONITOR), None);
        assert_eq!(
            watch.observe(Some([1100.0, 700.0]), MONITOR),
            Some(size(1100, 700))
        );
    }

    #[test]
    fn an_expected_size_that_never_lands_is_swallowed_for_60_frames() {
        let mut watch = settled_at([800.0, 600.0]);
        watch.expect(size(1000, 700));

        for _ in 0..60 {
            assert_eq!(watch.observe(Some([800.0, 600.0]), MONITOR), None);
        }
        assert_eq!(
            watch.observe(Some([800.0, 600.0]), MONITOR),
            Some(size(800, 600))
        );
    }

    #[test]
    fn an_expected_minimum_size_is_not_matched_by_a_smaller_size_clamped_to_the_minimum() {
        let mut watch = WindowSizeWatch::default();
        watch.expect(size(500, 300));

        assert_eq!(watch.observe(Some([350.0, 184.0]), MONITOR), None);
        assert!(watch.waiting_for_expected_size());
        assert_eq!(watch.observe(Some([500.0, 300.0]), MONITOR), None);
        assert!(!watch.waiting_for_expected_size());
    }

    #[test]
    fn an_observed_size_below_the_smallest_window_is_reported_at_the_smallest_window() {
        let mut watch = settled_at([800.0, 600.0]);
        assert_eq!(
            watch.observe(Some([400.0, 250.0]), MONITOR),
            Some(size(500, 300))
        );
    }

    #[test]
    fn an_interface_scale_change_yields_the_same_native_logical_size_before_the_watch() {
        let mut watch = WindowSizeWatch::default();
        let at_150 = ViewportUnits::new(1.5, 2.25);
        let at_100 = ViewportUnits::new(1.0, 1.5);

        // 800 × 600 points at 150% Interface Scale is the same 1200 × 900
        // native logical size as 1200 × 900 points at 100%, so the watch sees
        // no change.
        assert_eq!(
            watch.observe(
                Some(at_150.logical_pixels_from_points([800.0, 600.0])),
                MONITOR
            ),
            None
        );
        assert_eq!(
            watch.observe(
                Some(at_100.logical_pixels_from_points([1200.0, 900.0])),
                MONITOR
            ),
            None
        );
    }

    #[test]
    fn non_positive_sizes_are_ignored() {
        let mut watch = WindowSizeWatch::default();
        assert_eq!(watch.observe(Some([0.0, 0.0]), MONITOR), None);
        assert_eq!(watch.observe(Some([800.0, 600.0]), MONITOR), None);

        assert_eq!(watch.observe(Some([0.0, 600.0]), MONITOR), None);
        assert_eq!(watch.observe(Some([800.0, -1.0]), MONITOR), None);
        assert_eq!(watch.observe(Some([800.0, 600.0]), MONITOR), None);
    }

    #[test]
    fn expected_landed_distinguishes_a_match_from_a_timeout() {
        let mut watch = settled_at([800.0, 600.0]);
        watch.expect(size(1000, 700));
        assert!(!watch.expected_landed());

        assert_eq!(watch.observe(Some([800.0, 600.0]), MONITOR), None);
        assert!(!watch.expected_landed());
        assert_eq!(watch.observe(Some([1000.0, 700.0]), MONITOR), None);
        assert!(!watch.waiting_for_expected_size());
        assert!(watch.expected_landed());

        watch.expect(size(1000, 700));
        assert!(!watch.expected_landed());
        for _ in 0..60 {
            assert_eq!(watch.observe(Some([800.0, 600.0]), MONITOR), None);
        }
        assert!(!watch.waiting_for_expected_size());
        assert!(!watch.expected_landed());
    }

    #[test]
    fn waiting_for_expected_size_tracks_the_requested_size() {
        let mut watch = WindowSizeWatch::default();
        assert!(!watch.waiting_for_expected_size());

        watch.expect(size(1000, 700));
        assert!(watch.waiting_for_expected_size());
        assert_eq!(watch.observe(Some([800.0, 600.0]), MONITOR), None);
        assert!(watch.waiting_for_expected_size());
        assert_eq!(watch.observe(Some([1000.0, 700.0]), MONITOR), None);
        assert!(!watch.waiting_for_expected_size());

        watch.expect(size(1000, 700));
        for _ in 0..60 {
            assert_eq!(watch.observe(Some([800.0, 600.0]), MONITOR), None);
        }
        assert!(!watch.waiting_for_expected_size());
    }
}
