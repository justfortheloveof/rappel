//! Pure pane geometry, paging and pane split gestures, derived from window
//! width, the left-pane knob and the measured left-pane rows.

use rappel_core::{HIDDEN_PERCENT, LEFT_PANE_PERCENT_RANGE, Settings};

/// The margin a screen's panel keeps on each side of its content.
pub(crate) const PANEL_MARGIN: f32 = 16.0;
/// Neither pane may be squeezed below this width.
const MIN_PANE_WIDTH: f32 = 160.0;
/// The width of the floating scroll bar while hovered or dragged; a resting
/// bar stays 2 px wide.
pub(crate) const SCROLL_BAR_WIDTH: f32 = 8.0;
/// The width a pane's content keeps free of its right edge, reserved for the
/// floating scroll bar. The framework's own allocation reserves that space
/// only while the bar is shown, so a constant band keeps every content width
/// fixed in every state: no reflow when content crosses the overflow boundary.
pub(crate) const SCROLL_BAR_BAND: f32 = SCROLL_BAR_WIDTH;
/// The gap between the bar and the pane's content.
pub(crate) const SCROLL_BAR_GAP: f32 = 2.0;
/// The right content margin every scrollable region keeps: band plus gap.
pub(crate) const SCROLL_CONTENT_MARGIN: f32 = SCROLL_BAR_BAND + SCROLL_BAR_GAP;

/// The computed widths of the two panes in a horizontal strip.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct PaneLayout {
    pub left: f32,
    pub right: f32,
    pub right_visible: bool,
}

/// The width both panes share inside a window of this inner width.
pub(crate) fn panes_width(window_width: f32) -> f32 {
    (window_width - 2.0 * PANEL_MARGIN).max(0.0)
}

/// Computes pane widths from the panes width and the stored left-pane percent.
///
/// A hidden pane leaves the strip entirely: it takes no width at all. When the
/// requested left width would leave less than `MIN_PANE_WIDTH` for the right
/// pane, the right pane hides and the left takes the whole width.
pub(crate) fn pane_layout(panes_width: f32, left_percent: u8) -> PaneLayout {
    let width = panes_width.max(0.0);
    let left = width_from_percent(width, left_percent).max(MIN_PANE_WIDTH);
    if left > width - MIN_PANE_WIDTH {
        return PaneLayout {
            left: width,
            right: 0.0,
            right_visible: false,
        };
    }
    PaneLayout {
        left,
        right: width - left,
        right_visible: true,
    }
}

/// The left-pane percent that shows or hides the right pane, or `None` when
/// it already is in that state. Showing it restores the remembered percent,
/// lowered when needed so the right pane fits.
pub(crate) fn visibility_percent(
    visible: bool,
    panes_width: f32,
    stored: u8,
    remembered: u8,
) -> Option<u8> {
    if pane_layout(panes_width, stored).right_visible == visible {
        return None;
    }
    if visible {
        Some(remembered.min(max_visible_percent(panes_width)))
    } else {
        Some(HIDDEN_PERCENT)
    }
}

/// The largest left-pane percent that still leaves the right pane its minimum.
fn max_visible_percent(panes_width: f32) -> u8 {
    let percent = ((panes_width - MIN_PANE_WIDTH) * 100.0 / panes_width).floor();
    (percent as u8).clamp(
        *LEFT_PANE_PERCENT_RANGE.start(),
        *LEFT_PANE_PERCENT_RANGE.end(),
    )
}

/// The interactive handle a pane gesture or drag belongs to.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Grip {
    Divider,
    Edge,
}

/// A gesture on the divider or edge handle, with pointer x in window space.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum PaneGesture {
    DoubleClick(Grip),
    DragStart(Grip),
    Drag(Grip, f32),
    DragEnd(Grip),
}

#[derive(Clone, Copy, Debug)]
struct Drag {
    grip: Grip,
    left_percent: u8,
}

/// The split between the two panes while the divider or the edge grip is
/// dragged; the stored percent rules otherwise.
#[derive(Debug, Default)]
pub(crate) struct PaneSplit {
    drag: Option<Drag>,
}

impl PaneSplit {
    /// The pane widths on screen: an in-progress drag wins over the stored percent.
    pub(crate) fn layout(&self, panes_width: f32, stored: u8) -> PaneLayout {
        pane_layout(panes_width, self.left_percent(stored))
    }

    /// Which grip is being dragged, if any.
    pub(crate) fn active_grip(&self) -> Option<Grip> {
        self.drag.map(|drag| drag.grip)
    }

    /// Follows one gesture and returns the left-pane percent it applies, if
    /// any. A drag applies its percent once, on release.
    pub(crate) fn gesture(
        &mut self,
        gesture: PaneGesture,
        panes_left: f32,
        panes_width: f32,
        stored: u8,
        remembered: u8,
    ) -> Option<u8> {
        match gesture {
            PaneGesture::DoubleClick(Grip::Divider) => {
                visibility_percent(false, panes_width, stored, remembered)
            }
            PaneGesture::DoubleClick(Grip::Edge) => {
                visibility_percent(true, panes_width, stored, remembered)
            }
            PaneGesture::DragStart(grip) => {
                self.start_drag(grip, stored);
                None
            }
            PaneGesture::Drag(grip, pointer_x) => {
                self.drag_to(grip, pointer_x - panes_left, panes_width, stored);
                None
            }
            PaneGesture::DragEnd(_) => self.drag.take().map(|drag| drag.left_percent),
        }
    }

    fn left_percent(&self, stored: u8) -> u8 {
        self.drag.map_or(stored, |drag| drag.left_percent)
    }

    fn start_drag(&mut self, grip: Grip, stored: u8) {
        self.drag = Some(Drag {
            grip,
            left_percent: stored,
        });
    }

    /// A cell too narrow for two panes keeps the percent the drag had.
    fn drag_to(&mut self, grip: Grip, left_width: f32, panes_width: f32, stored: u8) {
        let left_percent =
            dragged_percent(left_width, panes_width).unwrap_or(self.left_percent(stored));
        self.drag = Some(Drag { grip, left_percent });
    }
}

/// The percent a drag to this left width asks for, clamped so both panes keep
/// their minimum, or `None` when the panes cell cannot hold two panes.
fn dragged_percent(left_width: f32, panes_width: f32) -> Option<u8> {
    let max_left = panes_width - MIN_PANE_WIDTH;
    if max_left < MIN_PANE_WIDTH {
        return None;
    }
    let left = left_width.clamp(MIN_PANE_WIDTH, max_left);
    Some(percent_from_width(panes_width, left).min(max_visible_percent(panes_width)))
}

/// The left-pane width the stored percent asks for at this panes width.
fn width_from_percent(panes_width: f32, left_percent: u8) -> f32 {
    panes_width.max(0.0) * f32::from(left_percent) / 100.0
}

/// Converts a dragged pixel width back into the persisted percent knob.
fn percent_from_width(panes_width: f32, left_width: f32) -> u8 {
    if panes_width <= 0.0 {
        // A zero-width measurement has no percent of its own; fall back to the
        // shipped left-pane percent.
        return Settings::default().left_pane_percent;
    }
    let percent = (left_width * 100.0 / panes_width).round();
    (percent as u8).clamp(
        *LEFT_PANE_PERCENT_RANGE.start(),
        *LEFT_PANE_PERCENT_RANGE.end(),
    )
}

/// One frame's measurement of the left pane's rows. Every row in a frame has
/// the same height.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct RowMeasure {
    /// The visible height of the left pane's scroll area.
    pub viewport: f32,
    /// The height one row takes in that scroll area.
    pub row_height: f32,
    /// The gap between two rows.
    pub gap: f32,
}

/// How many rows are fully visible at once: one page of paging.
///
/// `n` rows and the `n - 1` gaps between them fit when
/// `n * row_height + (n - 1) * gap <= viewport`.
pub(crate) fn rows_per_page(rows: RowMeasure) -> usize {
    let fitting = (rows.viewport + rows.gap) / (rows.row_height + rows.gap);
    (fitting.floor() as usize).max(1)
}

#[cfg(test)]
mod tests {
    use super::{
        Grip, PaneGesture, PaneSplit, RowMeasure, pane_layout, panes_width, percent_from_width,
        rows_per_page, visibility_percent, width_from_percent,
    };

    fn rows(viewport: f32, row_height: f32, gap: f32) -> RowMeasure {
        RowMeasure {
            viewport,
            row_height,
            gap,
        }
    }

    #[test]
    fn rows_per_page_counts_the_rows_that_fit_in_the_viewport() {
        // Ten 20 px rows and the nine 3 px gaps between them take 227 px.
        assert_eq!(rows_per_page(rows(227.0, 20.0, 3.0)), 10);
        assert_eq!(rows_per_page(rows(226.0, 20.0, 3.0)), 9);
    }

    #[test]
    fn rows_per_page_clamps_a_short_viewport_to_one_row() {
        assert_eq!(rows_per_page(rows(19.0, 20.0, 3.0)), 1);
        assert_eq!(rows_per_page(rows(10.0, 20.0, 3.0)), 1);
        assert_eq!(rows_per_page(rows(0.0, 20.0, 3.0)), 1);
    }

    #[test]
    fn rows_per_page_steps_15_rows_without_metadata_or_11_with_it() {
        // Rows of 17.2 px and 31.7 px plus 16 px of padding band at 33.2 px
        // and 47.7 px: a 529 px viewport fits 15 and 11 of them.
        assert_eq!(rows_per_page(rows(529.0, 33.2, 0.0)), 15);
        assert_eq!(rows_per_page(rows(529.0, 47.7, 0.0)), 11);
    }

    #[test]
    fn panes_width_leaves_a_panel_margin_on_each_side() {
        assert_eq!(panes_width(800.0), 768.0);
    }

    #[test]
    fn default_split_shows_both_panes_at_800px() {
        assert_eq!(
            pane_layout(800.0, 34),
            super::PaneLayout {
                left: 272.0,
                right: 528.0,
                right_visible: true,
            }
        );
    }

    #[test]
    fn a_stored_100_takes_the_full_width() {
        let layout = pane_layout(800.0, 100);
        assert_eq!(layout.left, 800.0);
        assert_eq!(layout.right, 0.0);
        assert!(!layout.right_visible);
    }

    #[test]
    fn auto_hides_when_left_leaves_under_160px_for_right() {
        let layout = pane_layout(320.0, 80);
        assert_eq!(layout.left, 320.0);
        assert_eq!(layout.right, 0.0);
        assert!(!layout.right_visible);
    }

    #[test]
    fn exactly_enough_room_keeps_both_panes_visible() {
        assert_eq!(
            pane_layout(320.0, 50),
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
            pane_layout(800.0, 1),
            super::PaneLayout {
                left: 160.0,
                right: 640.0,
                right_visible: true,
            }
        );
    }

    #[test]
    fn re_expanding_restores_the_remembered_width() {
        assert!(!pane_layout(800.0, 100).right_visible);
        assert_eq!(visibility_percent(true, 800.0, 100, 50), Some(50));
        assert_eq!(pane_layout(800.0, 50).left, 400.0);
    }

    #[test]
    fn a_window_too_narrow_for_two_panes_hides_the_right_one() {
        let layout = pane_layout(200.0, 34);
        assert_eq!(layout.left, 200.0);
        assert!(!layout.right_visible);
    }

    #[test]
    fn widths_round_trip_through_the_percent_knob() {
        assert_eq!(width_from_percent(800.0, 34), 272.0);
        assert_eq!(percent_from_width(800.0, 272.0), 34);
        assert_eq!(percent_from_width(800.0, 0.0), 1);
        assert_eq!(percent_from_width(800.0, 800.0), 100);
        assert_eq!(percent_from_width(0.0, 272.0), 35);
    }

    #[test]
    fn settings_visibility_hides_and_restores_the_remembered_width() {
        assert_eq!(visibility_percent(false, 768.0, 34, 34), Some(100));
        assert_eq!(visibility_percent(true, 768.0, 100, 34), Some(34));
    }

    #[test]
    fn visible_keeps_room_for_the_right_pane_at_any_remembered_width() {
        assert_eq!(visibility_percent(true, 768.0, 100, 85), Some(79));
        assert!(pane_layout(768.0, 79).right_visible);
    }

    #[test]
    fn requesting_the_current_visibility_changes_nothing() {
        assert_eq!(visibility_percent(true, 768.0, 34, 34), None);
        assert_eq!(visibility_percent(false, 768.0, 100, 34), None);
    }

    const PANES_LEFT: f32 = 16.0;
    const PANES_WIDTH: f32 = 768.0;

    fn gesture(split: &mut PaneSplit, gesture: PaneGesture, stored: u8) -> Option<u8> {
        split.gesture(gesture, PANES_LEFT, PANES_WIDTH, stored, 34)
    }

    /// Drags the divider to `pointer_x` and returns what its release applies.
    fn divider_drag_to(pointer_x: f32, stored: u8) -> Option<u8> {
        let mut split = PaneSplit::default();
        assert_eq!(
            gesture(&mut split, PaneGesture::DragStart(Grip::Divider), stored),
            None
        );
        assert_eq!(
            gesture(
                &mut split,
                PaneGesture::Drag(Grip::Divider, pointer_x),
                stored
            ),
            None
        );
        gesture(&mut split, PaneGesture::DragEnd(Grip::Divider), stored)
    }

    #[test]
    fn a_far_right_drag_clamps_to_the_pane_minimum_without_collapsing() {
        assert_eq!(divider_drag_to(800.0, 34), Some(79));
        assert!(pane_layout(PANES_WIDTH, 79).right_visible);
    }

    #[test]
    fn dragging_left_restores_and_stores_the_new_width() {
        let mut split = PaneSplit::default();
        gesture(&mut split, PaneGesture::DragStart(Grip::Edge), 100);
        gesture(&mut split, PaneGesture::Drag(Grip::Edge, 400.0), 100);
        assert_eq!(
            gesture(&mut split, PaneGesture::DragEnd(Grip::Edge), 100),
            Some(50)
        );
        assert!(pane_layout(PANES_WIDTH, 50).right_visible);
    }

    #[test]
    fn a_drag_never_stores_a_width_below_the_pane_minimum() {
        assert_eq!(divider_drag_to(100.0, 34), Some(21));
        assert_eq!(pane_layout(PANES_WIDTH, 20).left, 160.0);
    }

    #[test]
    fn toggling_right_pane_restores_the_remembered_width() {
        let mut split = PaneSplit::default();
        assert_eq!(
            gesture(&mut split, PaneGesture::DoubleClick(Grip::Divider), 34),
            Some(100)
        );
        assert_eq!(
            gesture(&mut split, PaneGesture::DoubleClick(Grip::Edge), 100),
            Some(34)
        );
    }

    #[test]
    fn active_grip_tracks_which_grip_is_active() {
        let mut split = PaneSplit::default();
        assert_eq!(split.active_grip(), None);
        gesture(&mut split, PaneGesture::DragStart(Grip::Divider), 34);
        assert_eq!(split.active_grip(), Some(Grip::Divider));
        gesture(&mut split, PaneGesture::DragEnd(Grip::Divider), 34);
        assert_eq!(split.active_grip(), None);
        gesture(&mut split, PaneGesture::DragStart(Grip::Edge), 100);
        assert_eq!(split.active_grip(), Some(Grip::Edge));
        gesture(&mut split, PaneGesture::DragEnd(Grip::Edge), 100);
        assert_eq!(split.active_grip(), None);
    }

    #[test]
    fn a_drag_shows_its_width_but_returns_it_only_once_on_release() {
        let mut split = PaneSplit::default();
        gesture(&mut split, PaneGesture::DragStart(Grip::Edge), 34);
        assert_eq!(
            gesture(&mut split, PaneGesture::Drag(Grip::Edge, 400.0), 34),
            None
        );
        assert_eq!(split.layout(PANES_WIDTH, 34).left, 384.0);

        assert_eq!(
            gesture(&mut split, PaneGesture::DragEnd(Grip::Edge), 34),
            Some(50)
        );
        assert_eq!(
            gesture(&mut split, PaneGesture::DragEnd(Grip::Edge), 34),
            None
        );
        assert_eq!(split.layout(PANES_WIDTH, 34), pane_layout(PANES_WIDTH, 34));
    }

    #[test]
    fn a_drag_in_a_cell_too_narrow_for_two_panes_keeps_the_stored_width() {
        let mut split = PaneSplit::default();
        split.gesture(
            PaneGesture::DragStart(Grip::Divider),
            PANES_LEFT,
            300.0,
            34,
            34,
        );
        split.gesture(
            PaneGesture::Drag(Grip::Divider, 200.0),
            PANES_LEFT,
            300.0,
            34,
            34,
        );
        assert_eq!(split.layout(300.0, 34), pane_layout(300.0, 34));
        assert_eq!(
            split.gesture(
                PaneGesture::DragEnd(Grip::Divider),
                PANES_LEFT,
                300.0,
                34,
                34
            ),
            Some(34)
        );
    }

    #[test]
    fn an_edge_drag_restores_the_right_pane_mid_drag_and_keeps_the_edge_grip_active() {
        let mut split = PaneSplit::default();
        assert_eq!(
            gesture(&mut split, PaneGesture::DragStart(Grip::Edge), 100),
            None
        );
        assert_eq!(split.active_grip(), Some(Grip::Edge));
        assert!(!split.layout(PANES_WIDTH, 100).right_visible);
        assert_eq!(
            gesture(&mut split, PaneGesture::Drag(Grip::Edge, 400.0), 100),
            None
        );
        assert_eq!(split.active_grip(), Some(Grip::Edge));
        let layout = split.layout(PANES_WIDTH, 100);
        assert!(layout.right_visible);
        assert_eq!(layout.left, 384.0);
        assert_eq!(
            gesture(&mut split, PaneGesture::DragEnd(Grip::Edge), 100),
            Some(50)
        );
        assert_eq!(split.active_grip(), None);
    }

    #[test]
    fn drag_end_clears_either_active_grip_whatever_its_payload() {
        let mut split = PaneSplit::default();
        gesture(&mut split, PaneGesture::DragStart(Grip::Divider), 34);
        assert_eq!(
            gesture(&mut split, PaneGesture::DragEnd(Grip::Edge), 34),
            Some(34)
        );
        assert_eq!(split.active_grip(), None);
        assert_eq!(
            gesture(&mut split, PaneGesture::DragEnd(Grip::Divider), 34),
            None
        );

        gesture(&mut split, PaneGesture::DragStart(Grip::Edge), 100);
        gesture(&mut split, PaneGesture::Drag(Grip::Edge, 400.0), 100);
        assert_eq!(
            gesture(&mut split, PaneGesture::DragEnd(Grip::Divider), 100),
            Some(50)
        );
        assert_eq!(split.active_grip(), None);
    }
}
