//! Pure pane geometry, derived from window width and the left-pane knob.

use rappel_core::LEFT_PANE_PERCENT_RANGE;

/// Neither pane may be squeezed below this width.
pub(crate) const MIN_PANE_WIDTH: f32 = 160.0;

/// The computed widths of the two panes in a horizontal strip.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct PaneLayout {
    pub left: f32,
    pub right: f32,
    pub right_visible: bool,
}

/// Computes pane widths from the window width and the stored left-pane percent.
///
/// A hidden pane leaves the strip entirely: it takes no width at all. When the
/// requested left width would leave less than `MIN_PANE_WIDTH` for the right
/// pane, the right pane hides and the left takes the whole window. Re-expanding
/// simply clears the collapse flag, so the stored percent is the width
/// remembered from before hiding.
pub(crate) fn pane_layout(window_width: f32, left_percent: u8, collapsed: bool) -> PaneLayout {
    let window = window_width.max(0.0);
    let desired = width_from_percent(window, left_percent);
    if collapsed || desired > window - MIN_PANE_WIDTH {
        return PaneLayout {
            left: window,
            right: 0.0,
            right_visible: false,
        };
    }
    let left = desired.max(MIN_PANE_WIDTH).min(window);
    if left > window - MIN_PANE_WIDTH {
        return PaneLayout {
            left: window,
            right: 0.0,
            right_visible: false,
        };
    }
    PaneLayout {
        left,
        right: window - left,
        right_visible: true,
    }
}

/// The left-pane width the stored percent asks for at this window width.
pub(crate) fn width_from_percent(window_width: f32, left_percent: u8) -> f32 {
    window_width.max(0.0) * f32::from(left_percent) / 100.0
}

/// Converts a dragged pixel width back into the persisted percent knob.
pub(crate) fn percent_from_width(window_width: f32, left_width: f32) -> u8 {
    if window_width <= 0.0 {
        return 34;
    }
    let percent = (left_width * 100.0 / window_width).round();
    (percent as u8).clamp(
        *LEFT_PANE_PERCENT_RANGE.start(),
        *LEFT_PANE_PERCENT_RANGE.end(),
    )
}

#[cfg(test)]
mod tests {
    use super::{MIN_PANE_WIDTH, pane_layout, percent_from_width, width_from_percent};

    #[test]
    fn default_split_shows_both_panes_at_800px() {
        assert_eq!(
            pane_layout(800.0, 34, false),
            super::PaneLayout {
                left: 272.0,
                right: 528.0,
                right_visible: true,
            }
        );
    }

    #[test]
    fn a_collapsed_pane_takes_no_width_at_all() {
        let layout = pane_layout(800.0, 34, true);
        assert_eq!(layout.left, 800.0);
        assert_eq!(layout.right, 0.0);
        assert!(!layout.right_visible);
    }

    #[test]
    fn auto_hides_when_left_leaves_under_160px_for_right() {
        let layout = pane_layout(320.0, 80, false);
        assert_eq!(layout.left, 320.0);
        assert_eq!(layout.right, 0.0);
        assert!(!layout.right_visible);
    }

    #[test]
    fn exactly_enough_room_keeps_both_panes_visible() {
        assert_eq!(
            pane_layout(320.0, 50, false),
            super::PaneLayout {
                left: 160.0,
                right: 160.0,
                right_visible: true,
            }
        );
    }

    #[test]
    fn small_percent_clamps_left_to_the_minimum() {
        assert_eq!(
            pane_layout(800.0, 1, false),
            super::PaneLayout {
                left: MIN_PANE_WIDTH,
                right: 640.0,
                right_visible: true,
            }
        );
    }

    #[test]
    fn re_expanding_restores_the_remembered_width() {
        let hidden = pane_layout(800.0, 34, true);
        assert!(!hidden.right_visible);
        assert_eq!(pane_layout(800.0, 34, false).left, 272.0);
    }

    #[test]
    fn a_window_too_narrow_for_two_panes_hides_the_right_one() {
        let layout = pane_layout(200.0, 34, false);
        assert_eq!(layout.left, 200.0);
        assert!(!layout.right_visible);
    }

    #[test]
    fn widths_round_trip_through_the_percent_knob() {
        assert_eq!(width_from_percent(800.0, 34), 272.0);
        assert_eq!(percent_from_width(800.0, 272.0), 34);
        assert_eq!(percent_from_width(800.0, 0.0), 1);
        assert_eq!(percent_from_width(800.0, 800.0), 100);
        assert_eq!(percent_from_width(0.0, 272.0), 34);
    }
}
