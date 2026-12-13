//! The painted-output tests.

use eframe::egui::{Color32, CornerRadius, Id};

use crate::accent_fill;

use super::harness::*;
use super::*;

#[test]
fn the_settings_title_is_painted_in_the_accent() {
    let mut shell = settled_shell();
    shell.open_settings();

    assert_eq!(
        painted_text(&mut shell, &frame_context(), "Rappel Settings").colour,
        ACCENT,
        "the title is not in the accent"
    );
}

/// The form reads top to bottom in one fixed order, and White-space hints
/// sits in Display where it falls alphabetically. Every label in `order`
/// is painted exactly once on the settings screen.
#[test]
fn the_settings_rows_run_in_the_display_filtering_history_order() {
    let mut shell = settled_shell();
    shell.open_settings();
    let ctx = frame_context();
    // The grid's first frame is a sizing pass; the second is the settled
    // one whose geometry the order is read from.
    render_frame(&mut shell, &ctx, Vec::new());
    let texts = render_frame(&mut shell, &ctx, Vec::new());

    let order = [
        "Global Keybind",
        "Display",
        "Left-Pane Metadata",
        "Left-Pane Width",
        "Right-Pane Visibility",
        "Right-Pane Line Numbers",
        "White-space hints",
        "Window Width",
        "Window Height",
        "Filtering",
        "Clear Filter Field",
        "History Limits",
        "Maximum Entry Count",
        "Total History Size Budget",
        "Age Window",
        "Restore defaults",
    ];
    for pair in order.windows(2) {
        let above = find_text(&texts, pair[0]);
        let below = find_text(&texts, pair[1]);
        assert!(
            above.centre.y < below.centre.y,
            "{:?} at {} is not above {:?} at {}",
            pair[0],
            above.centre.y,
            pair[1],
            below.centre.y,
        );
    }
}

/// A drag over the settings screen's static text selects nothing, so the
/// copy key copies nothing. The History and Details panes keep their own
/// selection, which their drag-and-copy tests pin.
#[test]
fn a_drag_across_settings_text_copies_nothing() {
    let mut shell = settled_shell();
    shell.open_settings();
    // One context for the whole drag: egui hit-tests a frame's presses
    // against the widgets the previous frame painted.
    let ctx = frame_context();
    let texts = render_frame(&mut shell, &ctx, Vec::new());

    for content in ["Rappel Settings", "Global Keybind", "MiB"] {
        let text = find_text(&texts, content);
        let press = pos2(text.centre.x - text.width / 2.0 + 1.0, text.centre.y);
        let drag_to = pos2(text.centre.x + text.width / 2.0 - 1.0, text.centre.y);
        copied_texts(&mut shell, &ctx, press_at(press));
        copied_texts(&mut shell, &ctx, vec![Event::PointerMoved(drag_to)]);
        copied_texts(&mut shell, &ctx, release_at(drag_to));

        let copied = copied_texts(&mut shell, &ctx, vec![Event::Copy]);
        assert!(
            copied.is_empty(),
            "a drag over {content:?} copied {copied:?}"
        );
    }
}

#[test]
fn the_done_label_shares_the_gears_vertical_centre() {
    let mut shell = settled_shell();

    let gear_centre_y = painted_text(&mut shell, &frame_context(), GEAR_GLYPH)
        .centre
        .y;

    shell.open_settings();
    let done_centre_y = painted_text(&mut shell, &frame_context(), "Done").centre.y;

    assert!(
        (gear_centre_y - done_centre_y).abs() <= 1.0,
        "gear centre {gear_centre_y} is not on the Done centre {done_centre_y}"
    );
}

// The segmented rows' choice widths, the pill formula's own outputs for the
// two choices: pill_width("Visible") = 7 × 6.5 + 14 = 59.5 and
// pill_width("Hidden") = 6 × 6.5 + 14 = 53.
const VISIBLE_CHOICE_WIDTH: f32 = 59.5;
const HIDDEN_CHOICE_WIDTH: f32 = 53.0;
// The container spans both choices with no gap between them: 59.5 + 53.
const SEGMENTED_CONTAINER_WIDTH: f32 = 112.5;
// Fully rounded ends: half the 20 px settings row height.
const PILL_CORNER_RADIUS: CornerRadius = CornerRadius::same(10);

/// A settings row's one rounded container: its single 1 px accent outline,
/// read from the row named `row_label`. Panics on any other count of
/// outlines, so the old painting's per-pill outlines cannot pass unnoticed.
fn settings_container<'a>(frame: &'a PaintedFrame, row_label: &str) -> &'a PaintedRect {
    let label = find_text(&frame.texts, row_label);
    let outlines: Vec<&PaintedRect> = rects_in_band(&frame.rects, row_band(label))
        .into_iter()
        .filter(|rect| rect.stroke_width == 1.0 && rect.stroke_color == ACCENT)
        .collect();
    assert_eq!(
        outlines.len(),
        1,
        "the {row_label:?} row paints {} 1 px accent outlines, not one container",
        outlines.len()
    );
    outlines[0]
}

/// The painted rects in `row_label`'s row band filled with the accent family's
/// translucent alpha — the hover fill. The colour is read back unmultiplied,
/// so the comparison is on the accent's own channels (the prior art in
/// `accent_tests.rs`), never on egui's premultiplied bytes.
fn accent_fill_rects<'a>(frame: &'a PaintedFrame, row_label: &str) -> Vec<&'a PaintedRect> {
    let label = find_text(&frame.texts, row_label);
    rects_in_band(&frame.rects, row_band(label))
        .into_iter()
        .filter(|rect| rect.fill.to_srgba_unmultiplied() == accent_fill().to_srgba_unmultiplied())
        .collect()
}

/// A settled settings frame: the shell with settings open, rendered twice so
/// the grid's sizing pass is behind it, read for both shape kinds.
fn settled_settings_frame() -> (UiShell, eframe::egui::Context, PaintedFrame) {
    settled_settings_frame_with(Settings::default())
}

/// A settled settings frame under `settings` instead of the shipped defaults:
/// the shell carries the given settings, the screen opens, and the frame
/// settles past the grid's sizing pass, read for both shape kinds.
fn settled_settings_frame_with(
    settings: Settings,
) -> (UiShell, eframe::egui::Context, PaintedFrame) {
    let mut shell = UiShell::new(SettingsKeeper::new(settings, None));
    shell.first_frame = false;
    shell.open_settings();
    let ctx = frame_context();
    // The grid's first frame is a sizing pass; the second is the settled one.
    render_frame(&mut shell, &ctx, Vec::new());
    let frame = render_frame_shapes(&mut shell, &ctx, Vec::new());
    (shell, ctx, frame)
}

/// The one choice text named `choice_label`, read from `row_label`'s row band.
fn choice_text<'a>(
    frame: &'a PaintedFrame,
    row_label: &str,
    choice_label: &str,
) -> &'a PaintedText {
    let row = find_text(&frame.texts, row_label);
    texts_in_band(&frame.texts, row_band(row))
        .into_iter()
        .find(|text| text.text == choice_label)
        .unwrap_or_else(|| panic!("the {row_label:?} row paints no {choice_label:?} text"))
}

/// The white-space hints row paints one rounded container across both
/// choices: a single 1 px accent outline with fully rounded ends, exactly as
/// wide as the two choices' widths added together, spanning both choice
/// texts — no separate pills and no gap between the choices.
#[test]
fn the_white_space_hints_row_paints_one_rounded_container_across_both_choices() {
    let (_, _, frame) = settled_settings_frame();

    let container = settings_container(&frame, "White-space hints");
    let label = find_text(&frame.texts, "White-space hints");

    assert_eq!(
        container.corner_radius, PILL_CORNER_RADIUS,
        "the container's corners are not fully rounded"
    );
    assert_eq!(
        container.rect.width(),
        SEGMENTED_CONTAINER_WIDTH,
        "the container is not as wide as both choices together"
    );
    assert_eq!(
        container.rect.height(),
        20.0,
        "the container is not the settings row height"
    );
    assert_eq!(
        container.fill,
        Color32::TRANSPARENT,
        "the container paints a background fill"
    );
    // The container spans both choices: each choice's text centre falls
    // inside it, so no gap separates the choices.
    let row_texts = texts_in_band(&frame.texts, row_band(label));
    for choice in ["Visible", "Hidden"] {
        let text = row_texts
            .iter()
            .find(|text| text.text == choice)
            .unwrap_or_else(|| panic!("the row paints no {choice:?} text"));
        assert!(
            container.rect.contains(text.centre),
            "the {choice:?} text at {:?} falls outside the container {:?}",
            text.centre,
            container.rect,
        );
    }
}

/// With the default setting Visible, the active choice's segment is filled
/// with the accent inset inside the container over its cell and painted in
/// white, while the other choice shows accent text on a transparent fill:
/// no accent fill — translucent or otherwise — covers the Hidden cell.
#[test]
fn the_white_space_hints_row_fills_the_active_choice_and_leaves_the_other_plain() {
    let (_, _, frame) = settled_settings_frame();

    let container = settings_container(&frame, "White-space hints");
    let label = find_text(&frame.texts, "White-space hints");

    // The active choice: white text on an accent fill inset inside the
    // container, over the Visible cell.
    let visible = choice_text(&frame, "White-space hints", "Visible");
    assert_eq!(
        visible.colour,
        Color32::WHITE,
        "the active choice is not painted in white"
    );
    let fills: Vec<&PaintedRect> = rects_in_band(&frame.rects, row_band(label))
        .into_iter()
        .filter(|rect| rect.fill == ACCENT)
        .collect();
    assert_eq!(
        fills.len(),
        1,
        "the row paints {} accent fills, not one",
        fills.len()
    );
    let fill = fills[0];
    assert!(
        container.rect.left() < fill.rect.left()
            && fill.rect.right() < container.rect.right()
            && container.rect.top() < fill.rect.top()
            && fill.rect.bottom() < container.rect.bottom(),
        "the accent fill {:?} is not inset inside the container {:?}",
        fill.rect,
        container.rect,
    );
    assert!(
        fill.rect.center().x < container.rect.left() + VISIBLE_CHOICE_WIDTH,
        "the accent fill at {:?} is not over the Visible cell",
        fill.rect,
    );

    // The other choice: accent text, and no filled rect over its cell.
    let hidden = choice_text(&frame, "White-space hints", "Hidden");
    assert_eq!(
        hidden.colour, ACCENT,
        "the other choice is not in the accent"
    );
    let hidden_cell = Rect::from_x_y_ranges(
        (container.rect.left() + VISIBLE_CHOICE_WIDTH)..=container.rect.right(),
        container.rect.top()..=container.rect.bottom(),
    );
    let filled_over_hidden: Vec<&PaintedRect> = rects_in_band(&frame.rects, row_band(label))
        .into_iter()
        .filter(|rect| rect.fill != Color32::TRANSPARENT && rect.rect.intersects(hidden_cell))
        .collect();
    assert!(
        filled_over_hidden.is_empty(),
        "filled rects {:?} cover the Hidden cell",
        filled_over_hidden,
    );
}

/// Clicking a segment still chooses it: after a click on the Hidden
/// segment, the next frame paints the accent fill over the Hidden cell with
/// white text on "Hidden" and accent text on the now-plain "Visible",
/// inside the same container.
#[test]
fn a_click_on_the_white_space_hints_row_moves_the_accent_fill_to_the_clicked_choice() {
    // One context for the whole workflow: egui hit-tests a frame's clicks
    // against the widgets the previous frame painted.
    let (mut shell, ctx, frame) = settled_settings_frame();
    let container = settings_container(&frame, "White-space hints");

    // The Hidden segment's centre: the cell right of the Visible choice's.
    let hidden_centre = pos2(
        container.rect.right() - HIDDEN_CHOICE_WIDTH / 2.0,
        container.rect.center().y,
    );
    render_frame_shapes(&mut shell, &ctx, click_at(hidden_centre));
    // The frame after the click, painted from the chosen setting.
    let frame = render_frame_shapes(&mut shell, &ctx, Vec::new());

    let container = settings_container(&frame, "White-space hints");
    let label = find_text(&frame.texts, "White-space hints");
    let visible = choice_text(&frame, "White-space hints", "Visible");
    let hidden = choice_text(&frame, "White-space hints", "Hidden");
    assert_eq!(
        hidden.colour,
        Color32::WHITE,
        "the chosen choice is not painted in white"
    );
    assert_eq!(
        visible.colour, ACCENT,
        "the unchosen choice is not in the accent"
    );
    let fills: Vec<&PaintedRect> = rects_in_band(&frame.rects, row_band(label))
        .into_iter()
        .filter(|rect| rect.fill == ACCENT)
        .collect();
    assert_eq!(
        fills.len(),
        1,
        "the row paints {} accent fills, not one",
        fills.len()
    );
    assert!(
        fills[0].rect.center().x > container.rect.left() + VISIBLE_CHOICE_WIDTH
            && fills[0].rect.center().x < container.rect.right(),
        "the accent fill at {:?} is not over the Hidden cell",
        fills[0].rect,
    );
}

/// Hovering the unselected choice fills its whole segment cell with the
/// accent family's translucent alpha — the same hover feedback the pills
/// gave — while the selected choice keeps its solid chip. Moving the pointer
/// away clears the fill again.
#[test]
fn hovering_a_white_space_choice_fills_its_segment_and_leaving_clears_the_fill() {
    // One context for the whole workflow: egui hit-tests a frame's pointer
    // moves against the widgets the previous frame painted. The settled
    // frame's cell geometry is what the assertions read.
    let (mut shell, ctx, settled) = settled_settings_frame();
    let container = settings_container(&settled, "White-space hints");

    // The Hidden segment's cell: right of the Visible choice's width.
    let hidden_centre = pos2(
        container.rect.right() - HIDDEN_CHOICE_WIDTH / 2.0,
        container.rect.center().y,
    );
    let hidden_cell = Rect::from_x_y_ranges(
        (container.rect.left() + VISIBLE_CHOICE_WIDTH)..=container.rect.right(),
        container.rect.top()..=container.rect.bottom(),
    );

    // Hover the unselected Hidden segment: its cell fills with the
    // translucent accent, and no translucent fill reaches over the Visible
    // cell (whose solid chip is a different colour).
    let frame = render_frame_shapes(&mut shell, &ctx, move_to(hidden_centre));
    let fills = accent_fill_rects(&frame, "White-space hints");
    assert_eq!(
        fills.len(),
        1,
        "hovering paints {} translucent accent fills, not one",
        fills.len()
    );
    assert_eq!(
        fills[0].rect, hidden_cell,
        "the hover fill at {:?} does not fill the whole Hidden cell",
        fills[0].rect,
    );

    // Move the pointer away from the row: the hover fill clears, leaving no
    // translucent accent fill over either cell.
    let away = pos2(container.rect.center().x, container.rect.top() - 20.0);
    let frame = render_frame_shapes(&mut shell, &ctx, move_to(away));
    let fills = accent_fill_rects(&frame, "White-space hints");
    assert!(
        fills.is_empty(),
        "the hover fill {:?} survives the pointer leaving the row",
        fills,
    );
}

/// The focused choice paints a 2 px accent outline on its own cell while the
/// container keeps its thin 1 px outline: focus thickens the focused segment,
/// not the whole container, and it does not replace the container's outline.
///
/// egui does not focus a clicked `interact` widget, and keyboard automation
/// remains a known gap, so the test grants the Hidden segment the focus Tab
/// would leave behind and pins only the painted contract.
#[test]
fn the_focused_white_space_choice_shows_a_thicker_outline_while_the_container_stays_thin() {
    let (mut shell, ctx, settled) = settled_settings_frame();
    let container = settings_container(&settled, "White-space hints");

    // Give the Hidden segment keyboard focus — the state Tab leaves behind.
    let hidden_id = Id::unique("rappel_settings_white_space_hints").with("Hidden");
    ctx.memory_mut(|m| m.request_focus(hidden_id));
    let frame = render_frame_shapes(&mut shell, &ctx, Vec::new());

    let label = find_text(&frame.texts, "White-space hints");
    let row_rects = rects_in_band(&frame.rects, row_band(label));

    // Exactly one 2 px accent outline: the focused Hidden segment's ring.
    let thick: Vec<&PaintedRect> = row_rects
        .into_iter()
        .filter(|rect| rect.stroke_width == 2.0 && rect.stroke_color == ACCENT)
        .collect();
    assert_eq!(
        thick.len(),
        1,
        "the row paints {} 2 px accent outlines, not one",
        thick.len()
    );
    // The ring sits over the Hidden segment's cell, not the Visible one.
    assert!(
        thick[0].rect.center().x > container.rect.left() + VISIBLE_CHOICE_WIDTH
            && thick[0].rect.center().x < container.rect.right(),
        "the 2 px outline at {:?} is not over the Hidden cell",
        thick[0].rect,
    );

    // The container keeps its thin 1 px accent outline, unmoved: the focus
    // ring thickened the segment, it did not replace the container.
    let container_after = settings_container(&frame, "White-space hints");
    assert_eq!(
        container_after.rect, container.rect,
        "the container's outline moved when a segment was focused"
    );
}

/// The right-pane visibility row paints one rounded container across both
/// choices: a single 1 px accent outline with fully rounded ends, exactly as
/// wide as the two choices' widths added together, spanning both choice
/// texts — no separate pills and no gap between the choices.
#[test]
fn the_right_pane_visibility_row_paints_one_rounded_container_across_both_choices() {
    let (_, _, frame) = settled_settings_frame();

    let container = settings_container(&frame, "Right-Pane Visibility");
    let label = find_text(&frame.texts, "Right-Pane Visibility");

    assert_eq!(
        container.corner_radius, PILL_CORNER_RADIUS,
        "the container's corners are not fully rounded"
    );
    assert_eq!(
        container.rect.width(),
        SEGMENTED_CONTAINER_WIDTH,
        "the container is not as wide as both choices together"
    );
    assert_eq!(
        container.rect.height(),
        20.0,
        "the container is not the settings row height"
    );
    assert_eq!(
        container.fill,
        Color32::TRANSPARENT,
        "the container paints a background fill"
    );
    // The container spans both choices: each choice's text centre falls
    // inside it, so no gap separates the choices.
    let row_texts = texts_in_band(&frame.texts, row_band(label));
    for choice in ["Visible", "Hidden"] {
        let text = row_texts
            .iter()
            .find(|text| text.text == choice)
            .unwrap_or_else(|| panic!("the row paints no {choice:?} text"));
        assert!(
            container.rect.contains(text.centre),
            "the {choice:?} text at {:?} falls outside the container {:?}",
            text.centre,
            container.rect,
        );
    }
}

/// The right pane's visibility is derived, and the default derives Visible:
/// the active choice's segment is filled with the accent inset inside the
/// container over its cell and painted in white, while the other choice shows
/// accent text on a transparent fill: no accent fill — translucent or
/// otherwise — covers the Hidden cell.
#[test]
fn the_right_pane_visibility_row_fills_the_active_choice_and_leaves_the_other_plain() {
    let (_, _, frame) = settled_settings_frame();

    let container = settings_container(&frame, "Right-Pane Visibility");
    let label = find_text(&frame.texts, "Right-Pane Visibility");

    // The active choice: white text on an accent fill inset inside the
    // container, over the Visible cell.
    let visible = choice_text(&frame, "Right-Pane Visibility", "Visible");
    assert_eq!(
        visible.colour,
        Color32::WHITE,
        "the active choice is not painted in white"
    );
    let fills: Vec<&PaintedRect> = rects_in_band(&frame.rects, row_band(label))
        .into_iter()
        .filter(|rect| rect.fill == ACCENT)
        .collect();
    assert_eq!(
        fills.len(),
        1,
        "the row paints {} accent fills, not one",
        fills.len()
    );
    let fill = fills[0];
    assert!(
        container.rect.left() < fill.rect.left()
            && fill.rect.right() < container.rect.right()
            && container.rect.top() < fill.rect.top()
            && fill.rect.bottom() < container.rect.bottom(),
        "the accent fill {:?} is not inset inside the container {:?}",
        fill.rect,
        container.rect,
    );
    assert!(
        fill.rect.center().x < container.rect.left() + VISIBLE_CHOICE_WIDTH,
        "the accent fill at {:?} is not over the Visible cell",
        fill.rect,
    );

    // The other choice: accent text, and no filled rect over its cell.
    let hidden = choice_text(&frame, "Right-Pane Visibility", "Hidden");
    assert_eq!(
        hidden.colour, ACCENT,
        "the other choice is not in the accent"
    );
    let hidden_cell = Rect::from_x_y_ranges(
        (container.rect.left() + VISIBLE_CHOICE_WIDTH)..=container.rect.right(),
        container.rect.top()..=container.rect.bottom(),
    );
    let filled_over_hidden: Vec<&PaintedRect> = rects_in_band(&frame.rects, row_band(label))
        .into_iter()
        .filter(|rect| rect.fill != Color32::TRANSPARENT && rect.rect.intersects(hidden_cell))
        .collect();
    assert!(
        filled_over_hidden.is_empty(),
        "filled rects {:?} cover the Hidden cell",
        filled_over_hidden,
    );
}

/// The right-pane line numbers row paints one rounded container across both
/// choices: a single 1 px accent outline with fully rounded ends, exactly as
/// wide as the two choices' widths added together, spanning both choice
/// texts — no separate pills and no gap between the choices.
#[test]
fn the_right_pane_line_numbers_row_paints_one_rounded_container_across_both_choices() {
    let (_, _, frame) = settled_settings_frame();

    let container = settings_container(&frame, "Right-Pane Line Numbers");
    let label = find_text(&frame.texts, "Right-Pane Line Numbers");

    assert_eq!(
        container.corner_radius, PILL_CORNER_RADIUS,
        "the container's corners are not fully rounded"
    );
    assert_eq!(
        container.rect.width(),
        SEGMENTED_CONTAINER_WIDTH,
        "the container is not as wide as both choices together"
    );
    assert_eq!(
        container.rect.height(),
        20.0,
        "the container is not the settings row height"
    );
    assert_eq!(
        container.fill,
        Color32::TRANSPARENT,
        "the container paints a background fill"
    );
    // The container spans both choices: each choice's text centre falls
    // inside it, so no gap separates the choices.
    let row_texts = texts_in_band(&frame.texts, row_band(label));
    for choice in ["Visible", "Hidden"] {
        let text = row_texts
            .iter()
            .find(|text| text.text == choice)
            .unwrap_or_else(|| panic!("the row paints no {choice:?} text"));
        assert!(
            container.rect.contains(text.centre),
            "the {choice:?} text at {:?} falls outside the container {:?}",
            text.centre,
            container.rect,
        );
    }
}

/// The default setting shows line numbers, so Visible is active: its segment
/// is filled with the accent inset inside the container over its cell and
/// painted in white, while the other choice shows accent text on a
/// transparent fill: no accent fill — translucent or otherwise — covers the
/// Hidden cell.
#[test]
fn the_right_pane_line_numbers_row_fills_the_active_choice_and_leaves_the_other_plain() {
    let (_, _, frame) = settled_settings_frame();

    let container = settings_container(&frame, "Right-Pane Line Numbers");
    let label = find_text(&frame.texts, "Right-Pane Line Numbers");

    // The active choice: white text on an accent fill inset inside the
    // container, over the Visible cell.
    let visible = choice_text(&frame, "Right-Pane Line Numbers", "Visible");
    assert_eq!(
        visible.colour,
        Color32::WHITE,
        "the active choice is not painted in white"
    );
    let fills: Vec<&PaintedRect> = rects_in_band(&frame.rects, row_band(label))
        .into_iter()
        .filter(|rect| rect.fill == ACCENT)
        .collect();
    assert_eq!(
        fills.len(),
        1,
        "the row paints {} accent fills, not one",
        fills.len()
    );
    let fill = fills[0];
    assert!(
        container.rect.left() < fill.rect.left()
            && fill.rect.right() < container.rect.right()
            && container.rect.top() < fill.rect.top()
            && fill.rect.bottom() < container.rect.bottom(),
        "the accent fill {:?} is not inset inside the container {:?}",
        fill.rect,
        container.rect,
    );
    assert!(
        fill.rect.center().x < container.rect.left() + VISIBLE_CHOICE_WIDTH,
        "the accent fill at {:?} is not over the Visible cell",
        fill.rect,
    );

    // The other choice: accent text, and no filled rect over its cell.
    let hidden = choice_text(&frame, "Right-Pane Line Numbers", "Hidden");
    assert_eq!(
        hidden.colour, ACCENT,
        "the other choice is not in the accent"
    );
    let hidden_cell = Rect::from_x_y_ranges(
        (container.rect.left() + VISIBLE_CHOICE_WIDTH)..=container.rect.right(),
        container.rect.top()..=container.rect.bottom(),
    );
    let filled_over_hidden: Vec<&PaintedRect> = rects_in_band(&frame.rects, row_band(label))
        .into_iter()
        .filter(|rect| rect.fill != Color32::TRANSPARENT && rect.rect.intersects(hidden_cell))
        .collect();
    assert!(
        filled_over_hidden.is_empty(),
        "filled rects {:?} cover the Hidden cell",
        filled_over_hidden,
    );
}

// The filter-mode row's choice widths, the pill formula's own outputs for the
// two choices: pill_width("Fuzzy") = 5 × 6.5 + 14 = 46.5 and
// pill_width("Substring") = 9 × 6.5 + 14 = 72.5.
const FUZZY_CHOICE_WIDTH: f32 = 46.5;
const SUBSTRING_CHOICE_WIDTH: f32 = 72.5;
// The container spans both choices with no gap between them: 46.5 + 72.5.
const FILTER_MODE_CONTAINER_WIDTH: f32 = 119.0;

/// The filter-mode control paints one rounded container across both choices,
/// still inside the Filtering section's header row: a single 1 px accent
/// outline with fully rounded ends, exactly as wide as the two choices' widths
/// added together, spanning both choice texts — no separate pills and no gap
/// between the choices. The container is read from the "Filtering" label's row
/// band, which pins the control to the section's header row.
#[test]
fn the_filter_mode_control_paints_one_rounded_container_in_the_filtering_header_row() {
    let (_, _, frame) = settled_settings_frame();

    let container = settings_container(&frame, "Filtering");
    let label = find_text(&frame.texts, "Filtering");

    assert_eq!(
        container.corner_radius, PILL_CORNER_RADIUS,
        "the container's corners are not fully rounded"
    );
    assert_eq!(
        container.rect.width(),
        FILTER_MODE_CONTAINER_WIDTH,
        "the container is not as wide as both choices together"
    );
    assert_eq!(
        container.rect.height(),
        20.0,
        "the container is not the settings row height"
    );
    assert_eq!(
        container.fill,
        Color32::TRANSPARENT,
        "the container paints a background fill"
    );
    // The container spans both choices: each choice's text centre falls
    // inside it, so no gap separates the choices.
    let row_texts = texts_in_band(&frame.texts, row_band(label));
    for choice in ["Fuzzy", "Substring"] {
        let text = row_texts
            .iter()
            .find(|text| text.text == choice)
            .unwrap_or_else(|| panic!("the row paints no {choice:?} text"));
        assert!(
            container.rect.contains(text.centre),
            "the {choice:?} text at {:?} falls outside the container {:?}",
            text.centre,
            container.rect,
        );
    }
}

/// The default setting filters Fuzzy, so the active choice's segment is filled
/// with the accent inset inside the container over its cell and painted in
/// white, while the other choice shows accent text on a transparent fill: no
/// accent fill — translucent or otherwise — covers the Substring cell.
#[test]
fn the_filter_mode_row_fills_the_active_choice_and_leaves_the_other_plain() {
    let (_, _, frame) = settled_settings_frame();

    let container = settings_container(&frame, "Filtering");
    let label = find_text(&frame.texts, "Filtering");

    // The active choice: white text on an accent fill inset inside the
    // container, over the Fuzzy cell.
    let fuzzy = choice_text(&frame, "Filtering", "Fuzzy");
    assert_eq!(
        fuzzy.colour,
        Color32::WHITE,
        "the active choice is not painted in white"
    );
    let fills: Vec<&PaintedRect> = rects_in_band(&frame.rects, row_band(label))
        .into_iter()
        .filter(|rect| rect.fill == ACCENT)
        .collect();
    assert_eq!(
        fills.len(),
        1,
        "the row paints {} accent fills, not one",
        fills.len()
    );
    let fill = fills[0];
    assert!(
        container.rect.left() < fill.rect.left()
            && fill.rect.right() < container.rect.right()
            && container.rect.top() < fill.rect.top()
            && fill.rect.bottom() < container.rect.bottom(),
        "the accent fill {:?} is not inset inside the container {:?}",
        fill.rect,
        container.rect,
    );
    assert!(
        fill.rect.center().x < container.rect.left() + FUZZY_CHOICE_WIDTH,
        "the accent fill at {:?} is not over the Fuzzy cell",
        fill.rect,
    );

    // The other choice: accent text, and no filled rect over its cell.
    let substring = choice_text(&frame, "Filtering", "Substring");
    assert_eq!(
        substring.colour, ACCENT,
        "the other choice is not in the accent"
    );
    let substring_cell = Rect::from_x_y_ranges(
        (container.rect.left() + FUZZY_CHOICE_WIDTH)
            ..=(container.rect.left() + FUZZY_CHOICE_WIDTH + SUBSTRING_CHOICE_WIDTH),
        container.rect.top()..=container.rect.bottom(),
    );
    let filled_over_substring: Vec<&PaintedRect> = rects_in_band(&frame.rects, row_band(label))
        .into_iter()
        .filter(|rect| rect.fill != Color32::TRANSPARENT && rect.rect.intersects(substring_cell))
        .collect();
    assert!(
        filled_over_substring.is_empty(),
        "filled rects {:?} cover the Substring cell",
        filled_over_substring,
    );
}

// The Clear Filter Field row's choice widths, the pill formula's own outputs
// for the two choices: pill_width("Always") = 6 × 6.5 + 14 = 53 and
// pill_width("On Selection") = 12 × 6.5 + 14 = 92.
const ALWAYS_CHOICE_WIDTH: f32 = 53.0;
const ON_SELECTION_CHOICE_WIDTH: f32 = 92.0;
// The container spans both choices with no gap between them: 53 + 92.
const CLEAR_FILTER_FIELD_CONTAINER_WIDTH: f32 = 145.0;

/// The Clear Filter Field row paints one rounded container across both
/// choices: a single 1 px accent outline with fully rounded ends, exactly as
/// wide as the two choices' widths added together, spanning both choice
/// texts — no separate pills and no gap between the choices.
#[test]
fn the_clear_filter_field_row_paints_one_rounded_container_across_both_choices() {
    let (_, _, frame) = settled_settings_frame();

    let container = settings_container(&frame, "Clear Filter Field");
    let label = find_text(&frame.texts, "Clear Filter Field");

    assert_eq!(
        container.corner_radius, PILL_CORNER_RADIUS,
        "the container's corners are not fully rounded"
    );
    assert_eq!(
        container.rect.width(),
        CLEAR_FILTER_FIELD_CONTAINER_WIDTH,
        "the container is not as wide as both choices together"
    );
    assert_eq!(
        container.rect.height(),
        20.0,
        "the container is not the settings row height"
    );
    assert_eq!(
        container.fill,
        Color32::TRANSPARENT,
        "the container paints a background fill"
    );
    // The container spans both choices: each choice's text centre falls
    // inside it, so no gap separates the choices.
    let row_texts = texts_in_band(&frame.texts, row_band(label));
    for choice in ["Always", "On Selection"] {
        let text = row_texts
            .iter()
            .find(|text| text.text == choice)
            .unwrap_or_else(|| panic!("the row paints no {choice:?} text"));
        assert!(
            container.rect.contains(text.centre),
            "the {choice:?} text at {:?} falls outside the container {:?}",
            text.centre,
            container.rect,
        );
    }
}

/// The default setting clears the field on selection, so the active choice's
/// segment is filled with the accent inset inside the container over its cell
/// and painted in white, while the other choice shows accent text on a
/// transparent fill: no accent fill — translucent or otherwise — covers the
/// Always cell.
#[test]
fn the_clear_filter_field_row_fills_the_active_choice_and_leaves_the_other_plain() {
    let (_, _, frame) = settled_settings_frame();

    let container = settings_container(&frame, "Clear Filter Field");
    let label = find_text(&frame.texts, "Clear Filter Field");

    // The active choice: white text on an accent fill inset inside the
    // container, over the On Selection cell.
    let on_selection = choice_text(&frame, "Clear Filter Field", "On Selection");
    assert_eq!(
        on_selection.colour,
        Color32::WHITE,
        "the active choice is not painted in white"
    );
    let fills: Vec<&PaintedRect> = rects_in_band(&frame.rects, row_band(label))
        .into_iter()
        .filter(|rect| rect.fill == ACCENT)
        .collect();
    assert_eq!(
        fills.len(),
        1,
        "the row paints {} accent fills, not one",
        fills.len()
    );
    let fill = fills[0];
    assert!(
        container.rect.left() < fill.rect.left()
            && fill.rect.right() < container.rect.right()
            && container.rect.top() < fill.rect.top()
            && fill.rect.bottom() < container.rect.bottom(),
        "the accent fill {:?} is not inset inside the container {:?}",
        fill.rect,
        container.rect,
    );
    assert!(
        fill.rect.center().x > container.rect.left() + ALWAYS_CHOICE_WIDTH
            && fill.rect.center().x
                < container.rect.left() + ALWAYS_CHOICE_WIDTH + ON_SELECTION_CHOICE_WIDTH,
        "the accent fill at {:?} is not over the On Selection cell",
        fill.rect,
    );

    // The other choice: accent text, and no filled rect over its cell.
    let always = choice_text(&frame, "Clear Filter Field", "Always");
    assert_eq!(
        always.colour, ACCENT,
        "the other choice is not in the accent"
    );
    let always_cell = Rect::from_x_y_ranges(
        container.rect.left()..=(container.rect.left() + ALWAYS_CHOICE_WIDTH),
        container.rect.top()..=container.rect.bottom(),
    );
    let filled_over_always: Vec<&PaintedRect> = rects_in_band(&frame.rects, row_band(label))
        .into_iter()
        .filter(|rect| rect.fill != Color32::TRANSPARENT && rect.rect.intersects(always_cell))
        .collect();
    assert!(
        filled_over_always.is_empty(),
        "filled rects {:?} cover the Always cell",
        filled_over_always,
    );
}

// The metadata row's five choice widths, the pill formula's own outputs:
// pill_width("None") = 4 × 6.5 + 14 = 40, pill_width("Age") =
// pill_width("All") = 3 × 6.5 + 14 = 33.5, and
// pill_width("Char Count") = pill_width("Line Count") = 10 × 6.5 + 14 = 79.
const NONE_CHOICE_WIDTH: f32 = 40.0;
const AGE_CHOICE_WIDTH: f32 = 33.5;
const CHAR_COUNT_CHOICE_WIDTH: f32 = 79.0;
const LINE_COUNT_CHOICE_WIDTH: f32 = 79.0;
const ALL_CHOICE_WIDTH: f32 = 33.5;
// The container spans all five choices with no gap between them:
// 40 + 33.5 + 79 + 79 + 33.5.
const METADATA_CONTAINER_WIDTH: f32 = 265.0;

/// The entry metadata row paints one rounded container across all five
/// choices: a single 1 px accent outline with fully rounded ends, exactly as
/// wide as the five choices' widths added together, spanning all five choice
/// texts — no separate pills and no gap between the choices.
#[test]
fn the_entry_metadata_row_paints_one_rounded_container_across_all_five_choices() {
    let (_, _, frame) = settled_settings_frame();

    let container = settings_container(&frame, "Left-Pane Metadata");
    let label = find_text(&frame.texts, "Left-Pane Metadata");

    assert_eq!(
        container.corner_radius, PILL_CORNER_RADIUS,
        "the container's corners are not fully rounded"
    );
    assert_eq!(
        container.rect.width(),
        METADATA_CONTAINER_WIDTH,
        "the container is not as wide as all five choices together"
    );
    assert_eq!(
        container.rect.height(),
        20.0,
        "the container is not the settings row height"
    );
    assert_eq!(
        container.fill,
        Color32::TRANSPARENT,
        "the container paints a background fill"
    );
    // The container spans all five choices: each choice's text centre falls
    // inside it, so no gap separates the choices.
    let row_texts = texts_in_band(&frame.texts, row_band(label));
    for choice in ["None", "Age", "Char Count", "Line Count", "All"] {
        let text = row_texts
            .iter()
            .find(|text| text.text == choice)
            .unwrap_or_else(|| panic!("the row paints no {choice:?} text"));
        assert!(
            container.rect.contains(text.centre),
            "the {choice:?} text at {:?} falls outside the container {:?}",
            text.centre,
            container.rect,
        );
    }
}

/// The metadata row's choices combine: with Age and Char Count chosen, each
/// lit segment fills with the accent independently — exactly two accent fills,
/// inset inside the container, one over the Age cell and one over the Char
/// Count cell, both with white text — while the unlit choices show accent text
/// with no filled rect over their cells.
#[test]
fn the_entry_metadata_row_fills_each_lit_choice_independently() {
    let (_, _, frame) = settled_settings_frame_with(Settings {
        left_pane_metadata: LeftPaneMetadata::age().union(LeftPaneMetadata::char_count()),
        ..Settings::default()
    });

    let container = settings_container(&frame, "Left-Pane Metadata");
    let label = find_text(&frame.texts, "Left-Pane Metadata");
    // The cell edges the segments share, left to right across the container.
    let left = container.rect.left();
    let none_end = left + NONE_CHOICE_WIDTH;
    let age_end = none_end + AGE_CHOICE_WIDTH;
    let char_count_end = age_end + CHAR_COUNT_CHOICE_WIDTH;
    let line_count_end = char_count_end + LINE_COUNT_CHOICE_WIDTH;

    // Both lit choices are painted in white.
    for choice in ["Age", "Char Count"] {
        assert_eq!(
            choice_text(&frame, "Left-Pane Metadata", choice).colour,
            Color32::WHITE,
            "the lit {choice:?} choice is not painted in white"
        );
    }

    // Exactly two accent fills: the row paints its segments left to right, so
    // the first sits over the Age cell and the second over the Char Count
    // cell, each inset inside the container.
    let fills: Vec<&PaintedRect> = rects_in_band(&frame.rects, row_band(label))
        .into_iter()
        .filter(|rect| rect.fill == ACCENT)
        .collect();
    assert_eq!(
        fills.len(),
        2,
        "the row paints {} accent fills, not two",
        fills.len()
    );
    for (fill, (cell_left, cell_right, choice)) in [
        (fills[0], (none_end, age_end, "Age")),
        (fills[1], (age_end, char_count_end, "Char Count")),
    ] {
        assert!(
            container.rect.left() < fill.rect.left()
                && fill.rect.right() < container.rect.right()
                && container.rect.top() < fill.rect.top()
                && fill.rect.bottom() < container.rect.bottom(),
            "the accent fill {:?} over the {choice:?} cell is not inset inside the container {:?}",
            fill.rect,
            container.rect,
        );
        assert!(
            fill.rect.center().x > cell_left && fill.rect.center().x < cell_right,
            "the accent fill at {:?} is not over the {choice:?} cell",
            fill.rect,
        );
    }

    // The unlit choices: accent text, and no filled rect over their cells.
    for choice in ["None", "Line Count", "All"] {
        assert_eq!(
            choice_text(&frame, "Left-Pane Metadata", choice).colour,
            ACCENT,
            "the unlit {choice:?} choice is not in the accent"
        );
    }
    let unlit_cells = [
        Rect::from_x_y_ranges(
            left..=none_end,
            container.rect.top()..=container.rect.bottom(),
        ),
        Rect::from_x_y_ranges(
            char_count_end..=line_count_end,
            container.rect.top()..=container.rect.bottom(),
        ),
        Rect::from_x_y_ranges(
            line_count_end..=container.rect.right(),
            container.rect.top()..=container.rect.bottom(),
        ),
    ];
    for cell in unlit_cells {
        let filled: Vec<&PaintedRect> = rects_in_band(&frame.rects, row_band(label))
            .into_iter()
            .filter(|rect| rect.fill != Color32::TRANSPARENT && rect.rect.intersects(cell))
            .collect();
        assert!(
            filled.is_empty(),
            "filled rects {:?} cover an unlit choice's cell",
            filled,
        );
    }
}

/// With no metadata chosen — the shipped default — the None choice lights on
/// its own: one accent fill over the None cell with white "None" text, while
/// the middle choices and All show accent text with no filled rect over their
/// cells. An end lights independently of the middle.
#[test]
fn the_entry_metadata_row_lights_none_on_its_own() {
    let (_, _, frame) = settled_settings_frame();

    let container = settings_container(&frame, "Left-Pane Metadata");
    let label = find_text(&frame.texts, "Left-Pane Metadata");

    assert_eq!(
        choice_text(&frame, "Left-Pane Metadata", "None").colour,
        Color32::WHITE,
        "the lit None choice is not painted in white"
    );
    let fills: Vec<&PaintedRect> = rects_in_band(&frame.rects, row_band(label))
        .into_iter()
        .filter(|rect| rect.fill == ACCENT)
        .collect();
    assert_eq!(
        fills.len(),
        1,
        "the row paints {} accent fills, not one",
        fills.len()
    );
    assert!(
        fills[0].rect.center().x > container.rect.left()
            && fills[0].rect.center().x < container.rect.left() + NONE_CHOICE_WIDTH,
        "the accent fill at {:?} is not over the None cell",
        fills[0].rect,
    );

    for choice in ["Age", "Char Count", "Line Count", "All"] {
        assert_eq!(
            choice_text(&frame, "Left-Pane Metadata", choice).colour,
            ACCENT,
            "the unlit {choice:?} choice is not in the accent"
        );
    }
    let plain_cell = Rect::from_x_y_ranges(
        (container.rect.left() + NONE_CHOICE_WIDTH)..=container.rect.right(),
        container.rect.top()..=container.rect.bottom(),
    );
    let filled: Vec<&PaintedRect> = rects_in_band(&frame.rects, row_band(label))
        .into_iter()
        .filter(|rect| rect.fill != Color32::TRANSPARENT && rect.rect.intersects(plain_cell))
        .collect();
    assert!(
        filled.is_empty(),
        "filled rects {:?} cover an unlit choice's cell",
        filled,
    );
}

/// With All chosen, the All choice lights on its own: one accent fill over the
/// All cell with white "All" text, while None and the middle choices show
/// accent text with no filled rect over their cells.
#[test]
fn the_entry_metadata_row_lights_all_on_its_own() {
    let (_, _, frame) = settled_settings_frame_with(Settings {
        left_pane_metadata: LeftPaneMetadata::all(),
        ..Settings::default()
    });

    let container = settings_container(&frame, "Left-Pane Metadata");
    let label = find_text(&frame.texts, "Left-Pane Metadata");

    assert_eq!(
        choice_text(&frame, "Left-Pane Metadata", "All").colour,
        Color32::WHITE,
        "the lit All choice is not painted in white"
    );
    let fills: Vec<&PaintedRect> = rects_in_band(&frame.rects, row_band(label))
        .into_iter()
        .filter(|rect| rect.fill == ACCENT)
        .collect();
    assert_eq!(
        fills.len(),
        1,
        "the row paints {} accent fills, not one",
        fills.len()
    );
    assert!(
        fills[0].rect.center().x > container.rect.right() - ALL_CHOICE_WIDTH
            && fills[0].rect.center().x < container.rect.right(),
        "the accent fill at {:?} is not over the All cell",
        fills[0].rect,
    );

    for choice in ["None", "Age", "Char Count", "Line Count"] {
        assert_eq!(
            choice_text(&frame, "Left-Pane Metadata", choice).colour,
            ACCENT,
            "the unlit {choice:?} choice is not in the accent"
        );
    }
    let plain_cell = Rect::from_x_y_ranges(
        container.rect.left()..=(container.rect.right() - ALL_CHOICE_WIDTH),
        container.rect.top()..=container.rect.bottom(),
    );
    let filled: Vec<&PaintedRect> = rects_in_band(&frame.rects, row_band(label))
        .into_iter()
        .filter(|rect| rect.fill != Color32::TRANSPARENT && rect.rect.intersects(plain_cell))
        .collect();
    assert!(
        filled.is_empty(),
        "filled rects {:?} cover an unlit choice's cell",
        filled,
    );
}

/// Clicking a segment still chooses it: from the default None, a click on the
/// Age segment lights Age on the next frame — the accent fill over the Age
/// cell with white text on it — and leaves the now-unlit None plain.
#[test]
fn a_click_on_the_entry_metadata_row_lights_the_clicked_choice() {
    // One context for the whole workflow: egui hit-tests a frame's clicks
    // against the widgets the previous frame painted.
    let (mut shell, ctx, frame) = settled_settings_frame();
    let container = settings_container(&frame, "Left-Pane Metadata");

    // The Age segment's centre: the cell right of the None choice's.
    let age_centre = pos2(
        container.rect.left() + NONE_CHOICE_WIDTH + AGE_CHOICE_WIDTH / 2.0,
        container.rect.center().y,
    );
    render_frame_shapes(&mut shell, &ctx, click_at(age_centre));
    // The frame after the click, painted from the chosen setting.
    let frame = render_frame_shapes(&mut shell, &ctx, Vec::new());

    let container = settings_container(&frame, "Left-Pane Metadata");
    let label = find_text(&frame.texts, "Left-Pane Metadata");
    let age = choice_text(&frame, "Left-Pane Metadata", "Age");
    let none = choice_text(&frame, "Left-Pane Metadata", "None");
    assert_eq!(
        age.colour,
        Color32::WHITE,
        "the clicked choice is not painted in white"
    );
    assert_eq!(
        none.colour, ACCENT,
        "the unclicked choice is not in the accent"
    );
    let fills: Vec<&PaintedRect> = rects_in_band(&frame.rects, row_band(label))
        .into_iter()
        .filter(|rect| rect.fill == ACCENT)
        .collect();
    assert_eq!(
        fills.len(),
        1,
        "the row paints {} accent fills, not one",
        fills.len()
    );
    assert!(
        fills[0].rect.center().x > container.rect.left() + NONE_CHOICE_WIDTH
            && fills[0].rect.center().x
                < container.rect.left() + NONE_CHOICE_WIDTH + AGE_CHOICE_WIDTH,
        "the accent fill at {:?} is not over the Age cell",
        fills[0].rect,
    );
}

#[test]
fn a_click_on_the_gear_opens_settings_and_on_done_closes_it() {
    let mut shell = settled_shell();
    // One context for the whole workflow: egui hit-tests a frame's clicks
    // against the widgets the previous frame painted, so a fresh context
    // per frame would have nothing to hit.
    let ctx = frame_context();

    let gear_centre = painted_text(&mut shell, &ctx, GEAR_GLYPH).centre;

    render_frame(&mut shell, &ctx, click_at(gear_centre));
    assert!(shell.settings_open());

    // One settled frame of the settings screen, so the next frame's
    // hit-test sees Done where the gear sat.
    render_frame(&mut shell, &ctx, Vec::new());

    render_frame(&mut shell, &ctx, click_at(gear_centre));
    assert!(!shell.settings_open());
}

/// A press held a full second — past egui's default click-duration limit —
/// and released on the same spot still opens settings, because the app
/// raises that limit so a hesitant gear click qualifies.
#[test]
fn a_slow_click_on_the_gear_still_opens_settings() {
    let mut shell = settled_shell();
    // One context for the whole workflow: egui hit-tests a frame's clicks
    // against the widgets the previous frame painted, so a fresh context
    // per frame would have nothing to hit.
    let ctx = frame_context();

    let gear_centre = painted_text(&mut shell, &ctx, GEAR_GLYPH).centre;

    // Press at the clock's zero, hold through a silent frame, and release
    // a second later on the same spot.
    render_frame_at_time(&mut shell, &ctx, press_at(gear_centre), Some(0.0));
    render_frame_at_time(&mut shell, &ctx, Vec::new(), None);
    render_frame_at_time(&mut shell, &ctx, release_at(gear_centre), Some(1.0));

    assert!(shell.settings_open());
}

/// A drag from one History row's text into the next row's text crosses the
/// first row's metadata line. The copy carries both rows' entry text and
/// no metadata, because the metadata lines are not selectable.
#[test]
fn a_drag_across_history_rows_copies_entry_text_and_no_metadata() {
    let mut shell = shell_with_entry_metadata();
    // One context for the whole drag: egui hit-tests a frame's presses
    // against the widgets the previous frame painted.
    let ctx = frame_context();

    // One settled frame, so the press frames hit-test the rows' widgets.
    let texts = render_frame(&mut shell, &ctx, Vec::new());
    let split_x = panes_split_x(&shell);
    let first_row = find_text(&texts, "beta");
    assert!(
        first_row.centre.x < split_x,
        "the first row is not in the History pane"
    );
    let second_row = find_text(&texts, "alpha");
    assert!(
        second_row.centre.x < split_x,
        "the second row is not in the History pane"
    );

    // Press the first row's first character and drag to the second row's
    // last character. The drag crosses the first row's metadata line.
    let press = pos2(
        first_row.centre.x - first_row.width / 2.0 + 1.0,
        first_row.centre.y,
    );
    let drag_to = pos2(
        second_row.centre.x + second_row.width / 2.0 - 1.0,
        second_row.centre.y,
    );
    copied_texts(&mut shell, &ctx, press_at(press));
    copied_texts(&mut shell, &ctx, vec![Event::PointerMoved(drag_to)]);
    copied_texts(&mut shell, &ctx, release_at(drag_to));

    // The copy key on a settled frame, as Ctrl-C arrives.
    let copied = copied_texts(&mut shell, &ctx, vec![Event::Copy]);
    assert_eq!(
        copied.len(),
        1,
        "the copy key issued {} copies",
        copied.len()
    );
    let text = &copied[0];
    assert!(
        text.contains("beta") && text.contains("alpha"),
        "the copy lost the dragged rows: {text:?}"
    );
    assert!(
        !text.contains("chars") && !text.contains("lines"),
        "the copy took the metadata line: {text:?}"
    );
}

/// The History rows' Entry text shares one left edge, clear of the Accent
/// bar painted at the row's left edge. The edge is pinned literally at
/// 27 px — the panel margin (16), the pane inset (8) and the bar's width
/// (3) — so the composition itself is the assertion, not the constants.
#[test]
fn the_history_rows_share_one_text_column_clear_of_the_accent_bar() {
    let mut shell = shell_with_entry_metadata();
    let texts = render_frame(&mut shell, &frame_context(), Vec::new());

    let beta = find_text(&texts, "beta");
    let alpha = find_text(&texts, "alpha");
    let beta_left = beta.centre.x - beta.width / 2.0;
    let alpha_left = alpha.centre.x - alpha.width / 2.0;

    assert_eq!(
        beta_left, alpha_left,
        "the two rows do not share one text column: {beta_left} vs {alpha_left}"
    );
    assert_eq!(
        alpha_left, 27.0,
        "the Entry text column does not start at the panel margin, the pane inset and the Accent bar's width"
    );
}

/// The row slot the pane measures is the pitch its rows are painted at: the
/// scroll area and the paging step both rely on the height being known
/// before any row is drawn.
#[test]
fn the_measured_row_height_is_the_painted_row_pitch() {
    for metadata in [LeftPaneMetadata::none(), LeftPaneMetadata::all()] {
        let settings = Settings {
            left_pane_metadata: metadata,
            ..Settings::default()
        };
        let mut shell = UiShell::new(SettingsKeeper::new(settings, None));
        shell.first_frame = false;
        for text in ["alpha", "beta", "gamma"] {
            shell
                .picker
                .capture(Capture::new(text, RecencyTime::new(Duration::from_secs(1))));
        }
        // Every row carries a Match, so the matched face is exercised too.
        shell.picker.set_query("a");

        let texts = render_frame(&mut shell, &frame_context(), Vec::new());
        let measure = shell
            .row_measure
            .expect("the pane measured its rows while painting them");
        let split_x = panes_split_x(&shell);
        let mut rows: Vec<&PaintedText> = texts
            .iter()
            .filter(|text| {
                text.centre.x < split_x && ["alpha", "beta", "gamma"].contains(&text.text.as_str())
            })
            .collect();
        rows.sort_by(|left, right| left.top.total_cmp(&right.top));
        assert_eq!(rows.len(), 3, "the pane paints every row of the short list");
        let pitch = rows[1].top - rows[0].top;

        assert!(
            (pitch - (measure.row_height + measure.gap)).abs() < 0.01,
            "the painted pitch {pitch} is not the measured row height {} (metadata {metadata:?})",
            measure.row_height + measure.gap
        );
    }
}

/// The pane paints the rows its viewport can show, not the whole History:
/// with a full 1 000-entry History, the painted rows are bounded by the
/// viewport's row count plus the framework's one overshoot row, they start at
/// the first result, and the oldest entry is far below the window.
#[test]
fn the_history_pane_paints_only_the_rows_its_viewport_shows() {
    let mut shell = UiShell::new(SettingsKeeper::new(Settings::default(), None));
    shell.first_frame = false;
    for index in 0..1_000u64 {
        shell.picker.capture(Capture::new(
            format!("entry {index:04}"),
            RecencyTime::new(Duration::from_secs(index + 1)),
        ));
    }

    let texts = render_frame(&mut shell, &frame_context(), Vec::new());
    let measure = shell
        .row_measure
        .expect("the pane measured its rows while painting them");
    let slot = measure.row_height + measure.gap;
    let bound = (measure.viewport / slot).ceil() as usize + 1;
    let split_x = panes_split_x(&shell);
    let mut rows: Vec<&PaintedText> = texts
        .iter()
        .filter(|text| text.centre.x < split_x && text.text.starts_with("entry "))
        .collect();
    rows.sort_by(|left, right| left.top.total_cmp(&right.top));

    assert!(
        rows.len() <= bound,
        "the pane painted {} rows, more than the viewport's {bound}",
        rows.len()
    );
    assert!(!rows.is_empty(), "the pane painted no rows at all");
    // The newest entry is rank 0, so the window starts with it and runs down
    // the recency order without gaps.
    let expected: Vec<String> = (0..rows.len())
        .map(|index| format!("entry {:04}", 999 - index))
        .collect();
    assert_eq!(
        rows.iter()
            .map(|text| text.text.clone())
            .collect::<Vec<_>>(),
        expected,
        "the painted rows are not the top of the result list"
    );
}

/// Paging the Highlighted entry far down the list reveals it: a later frame
/// paints its row and no longer paints the first result, and the window it
/// paints is the one around the highlight rather than the top of History.
#[test]
fn paging_the_highlight_reveals_a_row_outside_the_initial_window() {
    let mut shell = UiShell::new(SettingsKeeper::new(Settings::default(), None));
    shell.first_frame = false;
    for index in 0..1_000u64 {
        shell.picker.capture(Capture::new(
            format!("entry {index:04}"),
            RecencyTime::new(Duration::from_secs(index + 1)),
        ));
    }
    shell.picker.highlight_rank(0);
    let ctx = frame_context();
    // The first frame measures the rows, so paging knows a page's size.
    render_frame(&mut shell, &ctx, Vec::new());

    for _ in 0..5 {
        ctx.input_mut(|input| {
            input.events.push(Event::Key {
                key: eframe::egui::Key::PageDown,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: Modifiers::NONE,
            });
        });
        shell.logic(&ctx, FrameEvents::default());
    }
    let highlight = shell.picker.highlight().expect("a highlighted entry");
    assert!(
        highlight > 32,
        "the highlight did not move far down the list: {highlight}"
    );

    // Advance frames until the scroll animation settles on the new row.
    let mut texts = Vec::new();
    for _ in 0..60 {
        texts = render_frame(&mut shell, &ctx, Vec::new());
    }
    let split_x = panes_split_x(&shell);
    let rows: Vec<&PaintedText> = texts
        .iter()
        .filter(|text| text.centre.x < split_x && text.text.starts_with("entry "))
        .collect();
    let highlighted = shell
        .picker
        .highlighted()
        .expect("a highlighted entry")
        .display_text()
        .to_owned();

    assert!(
        rows.iter().any(|text| text.text == highlighted),
        "the pane does not paint the highlighted row {highlighted:?}"
    );
    assert!(
        !rows.iter().any(|text| text.text == "entry 0999"),
        "the first result is still painted after the reveal"
    );
}

/// A drag that starts in the Details pane's entry text and crosses its
/// metadata line, which sits above the text. The copy carries the entry
/// text and no metadata, because the metadata lines are not selectable.
#[test]
fn a_drag_across_the_details_metadata_line_copies_entry_text_and_no_metadata() {
    let mut shell = shell_with_entry_metadata();
    let ctx = frame_context();

    let texts = render_frame(&mut shell, &ctx, Vec::new());
    let split_x = panes_split_x(&shell);
    let content = texts
        .iter()
        .find(|text| text.text == "beta" && text.centre.x > split_x)
        .expect("the Details pane paints no entry text");
    let metadata = texts
        .iter()
        .find(|text| text.text.contains("chars") && text.centre.x > split_x)
        .expect("the Details pane paints no metadata");

    // Press the entry text's last character and drag up into the metadata
    // line above it.
    let press = pos2(
        content.centre.x + content.width / 2.0 - 1.0,
        content.centre.y,
    );
    let drag_to = pos2(
        metadata.centre.x - metadata.width / 2.0 + 1.0,
        metadata.centre.y,
    );
    copied_texts(&mut shell, &ctx, press_at(press));
    copied_texts(&mut shell, &ctx, vec![Event::PointerMoved(drag_to)]);
    copied_texts(&mut shell, &ctx, release_at(drag_to));

    let copied = copied_texts(&mut shell, &ctx, vec![Event::Copy]);
    assert_eq!(
        copied.len(),
        1,
        "the copy key issued {} copies",
        copied.len()
    );
    let text = &copied[0];
    assert!(
        text.contains("beta"),
        "the copy lost the dragged entry: {text:?}"
    );
    assert!(
        !text.contains("chars") && !text.contains("lines"),
        "the copy took the metadata line: {text:?}"
    );
}

/// A drag over one History entry whose whitespace carries marks: the
/// copy is the entry's source slice, edge whitespace included, exactly,
/// and holds no mark glyph. The marks are decoration painted over the
/// galley, so egui's selection copy never sees them; the frame's mark
/// asserts guard that the entry was in fact marked, so a leak could not
/// pass unnoticed. This constrains the row layout: it must not justify
/// the label, or a justified layout places edge whitespace outside the
/// label's selectable rect, where no press can reach it.
#[test]
fn a_drag_over_a_marked_history_entry_copies_the_source_slice_and_no_marks() {
    const ENTRY: &str = "  alpha\tbeta  gamma  ";
    let mut shell = shell_with_marked_entry(ENTRY);
    // One context for the whole drag: egui hit-tests a frame's presses
    // against the widgets the previous frame painted.
    let ctx = frame_context();

    // One settled frame, so the press frames hit-test the row's widget.
    let texts = render_frame(&mut shell, &ctx, Vec::new());
    let split_x = panes_split_x(&shell);
    let row = find_text(&texts, ENTRY);
    assert!(
        row.centre.x < split_x,
        "the marked row is not in the History pane"
    );
    // The row is marked: the frame paints both mark glyphs over the
    // History pane as separate shapes, never inside the row's galley.
    let marks_painted = |glyph: char| {
        texts
            .iter()
            .any(|text| text.text == glyph.to_string() && text.centre.x < split_x)
    };
    assert!(
        marks_painted(HINT_GLYPH),
        "the frame paints no space marks over the marked row"
    );
    assert!(
        marks_painted(TAB_HINT_GLYPH),
        "the frame paints no tab mark over the marked row"
    );

    // Press the row's first character and drag to its last character,
    // past the egui click threshold, then release.
    let press = pos2(row.centre.x - row.width / 2.0 + 1.0, row.centre.y);
    let drag_to = pos2(row.centre.x + row.width / 2.0 - 1.0, row.centre.y);
    copied_texts(&mut shell, &ctx, press_at(press));
    copied_texts(&mut shell, &ctx, vec![Event::PointerMoved(drag_to)]);
    copied_texts(&mut shell, &ctx, release_at(drag_to));

    // The copy key on a settled frame, as Ctrl-C arrives. Exact equality
    // catches any mark glyph or altered whitespace in the copy.
    let copied = copied_texts(&mut shell, &ctx, vec![Event::Copy]);
    assert_eq!(
        copied.len(),
        1,
        "the copy key issued {} copies",
        copied.len()
    );
    assert_eq!(copied[0], ENTRY, "the copy is not the source slice");
}

/// A drag over one Details entry whose leading and trailing whitespace
/// carries marks: the copy is the entry's source slice, exactly, edge
/// whitespace included, and holds no mark glyph. The Details label is not
/// justified, so its edge whitespace stays inside the galley rect and
/// selectable.
#[test]
fn a_drag_over_a_marked_details_entry_copies_the_source_slice_and_no_marks() {
    const ENTRY: &str = "  alpha\tbeta  ";
    let mut shell = shell_with_marked_entry(ENTRY);
    let ctx = frame_context();

    let texts = render_frame(&mut shell, &ctx, Vec::new());
    let split_x = panes_split_x(&shell);
    let content = texts
        .iter()
        .find(|text| text.text == ENTRY && text.centre.x > split_x)
        .expect("the Details pane paints no entry text");
    // The entry is marked: the frame paints both mark glyphs over the
    // Details pane as separate shapes, never inside the label's galley.
    let marks_painted = |glyph: char| {
        texts
            .iter()
            .any(|text| text.text == glyph.to_string() && text.centre.x > split_x)
    };
    assert!(
        marks_painted(HINT_GLYPH),
        "the frame paints no space marks over the marked entry"
    );
    assert!(
        marks_painted(TAB_HINT_GLYPH),
        "the frame paints no tab mark over the marked entry"
    );

    // Press the entry's first character and drag to its last character,
    // past the egui click threshold, then release.
    let press = pos2(
        content.centre.x - content.width / 2.0 + 1.0,
        content.centre.y,
    );
    let drag_to = pos2(
        content.centre.x + content.width / 2.0 - 1.0,
        content.centre.y,
    );
    copied_texts(&mut shell, &ctx, press_at(press));
    copied_texts(&mut shell, &ctx, vec![Event::PointerMoved(drag_to)]);
    copied_texts(&mut shell, &ctx, release_at(drag_to));

    let copied = copied_texts(&mut shell, &ctx, vec![Event::Copy]);
    assert_eq!(
        copied.len(),
        1,
        "the copy key issued {} copies",
        copied.len()
    );
    assert_eq!(copied[0], ENTRY, "the copy is not the source slice");
}

/// A single-row entry's content galley top sits at the top of the row it
/// occupies. The gutter digit is painted at the top of that same row, so its
/// galley top is an independent painted reading of the row's top edge. The
/// content and the digit are separately laid-out galleys, so their agreeing
/// tops measure today's geometry rather than holding by construction.
#[test]
fn a_single_row_entry_content_galley_top_sits_at_the_row_top() {
    let mut shell = shell_with_marked_entry("alpha");
    let ctx = frame_context();
    let texts = render_frame(&mut shell, &ctx, Vec::new());
    let split_x = panes_split_x(&shell);

    let content = texts
        .iter()
        .find(|text| text.text == "alpha" && text.centre.x > split_x)
        .expect("the Details pane paints no entry text");
    let digit = texts
        .iter()
        .find(|text| text.text == "1" && text.centre.x > split_x)
        .expect("the Details pane paints no gutter digit");

    assert_eq!(
        content.top, digit.top,
        "the content galley top {} does not sit at the row top {} of its gutter digit",
        content.top, digit.top
    );
}

/// The gutter digit is painted at the content's text size: both galleys are
/// laid out at the same size, so the digit's single-row galley is exactly as
/// tall as the single-row content galley beside it. A digit laid out at a
/// smaller face would paint a visibly shorter galley.
#[test]
fn the_gutter_digit_is_painted_at_the_content_s_text_size() {
    let mut shell = shell_with_marked_entry("alpha");
    let texts = render_frame(&mut shell, &frame_context(), Vec::new());

    let content = find_details_text(&texts, &shell, "alpha");
    let digit = find_details_text(&texts, &shell, "1");

    assert!(
        (galley_height(digit) - galley_height(content)).abs() < 0.01,
        "the gutter digit's galley is {} tall against the content's {}: the two are not the same text size",
        galley_height(digit),
        galley_height(content),
    );
}

/// A Logical line that wraps to several Visual rows keeps its single number on
/// its first Visual row: the digit's galley top equals the wrapped content
/// galley's top — the first visual row's top — and sits far above the wrapped
/// block's vertical centre, so the number cannot be the block's middle.
#[test]
fn a_wrapped_second_line_keeps_its_number_on_its_first_visual_row() {
    let long_line = "wrap ".repeat(30);
    let text = format!("alpha\n{long_line}");
    let mut shell = shell_with_marked_entry(&text);
    let texts = render_frame(&mut shell, &frame_context(), Vec::new());

    let first = find_details_text(&texts, &shell, "alpha");
    let wrapped = find_details_text(&texts, &shell, &long_line);
    let digit = find_details_text(&texts, &shell, "2");

    // The line really wraps: its galley stands taller than a single row's.
    assert!(
        galley_height(wrapped) > galley_height(first),
        "the second line did not wrap: its galley is {} tall against a single row's {}",
        galley_height(wrapped),
        galley_height(first),
    );
    // The number sits on the first visual row, not the wrapped block's middle.
    assert_eq!(
        digit.top, wrapped.top,
        "the digit's top {} does not sit at the wrapped line's first visual row top {}",
        digit.top, wrapped.top
    );
    assert!(
        (digit.top - wrapped.centre.y).abs() > 1.0,
        "the digit's top {} sits at the wrapped block's vertical centre {}",
        digit.top,
        wrapped.centre.y,
    );
}

/// With ten or more lines, the two-digit numbers align on their lines' first
/// visual rows exactly like the single-digit ones, and the widest number is
/// never clipped: the gutter column is wide enough for it at the digit's text
/// size, so its galley does not reach left of the column's own left edge —
/// read here as the edge the entry's text takes with the gutter off.
#[test]
fn two_digit_numbers_align_like_single_digits_and_are_never_clipped() {
    let lines: Vec<String> = (1..=12).map(|n| format!("line{n:02}")).collect();
    let text = lines.join("\n");
    let mut shell = shell_with_marked_entry(&text);
    let texts = render_frame(&mut shell, &frame_context(), Vec::new());

    for (index, line) in lines.iter().enumerate() {
        let content = find_details_text(&texts, &shell, line);
        let digit = find_details_text(&texts, &shell, &(index + 1).to_string());
        assert_eq!(
            digit.top,
            content.top,
            "the number {} does not sit at the top {} of its line {}",
            index + 1,
            content.top,
            line,
        );
    }

    // The column's left edge: where the entry's text starts with the gutter
    // off, the same pane geometry the guttered column sits in.
    let mut without_gutter = shell_with_marked_entry_and_settings(
        &text,
        Settings {
            right_pane_line_numbers: false,
            ..Settings::default()
        },
    );
    let plain_texts = render_frame(&mut without_gutter, &frame_context(), Vec::new());
    let plain_content = find_text(&plain_texts, &text);
    let column_start = plain_content.centre.x - plain_content.width / 2.0;

    let widest = find_details_text(&texts, &shell, "10");
    let widest_left = widest.centre.x - widest.width / 2.0;
    assert!(
        widest_left >= column_start - 0.5,
        "the two-digit number's galley reaches left of the gutter column: {} against the column's edge {}",
        widest_left,
        column_start,
    );
}

/// The gutter digit keeps the weak text colour: it paints in exactly the
/// colour the Details pane's metadata line takes, the face's quiet ink.
#[test]
fn the_gutter_digit_keeps_the_weak_text_colour() {
    let mut shell = shell_with_marked_entry("alpha");
    let texts = render_frame(&mut shell, &frame_context(), Vec::new());
    let split_x = panes_split_x(&shell);

    let digit = find_details_text(&texts, &shell, "1");
    let metadata = texts
        .iter()
        .find(|text| text.text.contains("chars") && text.centre.x > split_x)
        .expect("the Details pane paints no metadata line");

    assert_eq!(
        digit.colour, metadata.colour,
        "the gutter digit does not keep the weak text colour"
    );
}

/// The final empty line is numbered like any other Logical line: an entry
/// ending in a newline carries one more number than it has text lines, on the
/// empty line's own row.
#[test]
fn the_final_empty_line_is_numbered_like_any_other_logical_line() {
    let mut shell = shell_with_marked_entry("alpha\n");
    let texts = render_frame(&mut shell, &frame_context(), Vec::new());

    let first = find_details_text(&texts, &shell, "1");
    let last = find_details_text(&texts, &shell, "2");

    assert!(
        last.top > first.top,
        "the final empty line's number at {} does not sit below the first line's at {}",
        last.top,
        first.top,
    );
}
