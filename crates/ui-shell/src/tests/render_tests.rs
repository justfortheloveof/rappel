//! The painted-output tests.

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
    let split_x = panes_split_x(&shell);

    let content = texts
        .iter()
        .find(|text| text.text == "alpha" && text.centre.x > split_x)
        .expect("the Details pane paints no entry text");
    let digit = texts
        .iter()
        .find(|text| text.text == "1" && text.centre.x > split_x)
        .expect("the Details pane paints no gutter digit");

    // A single-row galley's height is twice its centre's offset from its top.
    let galley_height = |painted: &PaintedText| 2.0 * (painted.centre.y - painted.top);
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
    let split_x = panes_split_x(&shell);

    let first = texts
        .iter()
        .find(|text| text.text == "alpha" && text.centre.x > split_x)
        .expect("the Details pane paints no first line");
    let wrapped = texts
        .iter()
        .find(|text| text.text == long_line && text.centre.x > split_x)
        .expect("the Details pane paints no wrapped line");
    let digit = texts
        .iter()
        .find(|text| text.text == "2" && text.centre.x > split_x)
        .expect("the Details pane paints no gutter digit");

    // A single-row galley's height is twice its centre's offset from its top.
    let galley_height = |painted: &PaintedText| 2.0 * (painted.centre.y - painted.top);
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
    let split_x = panes_split_x(&shell);

    for (index, line) in lines.iter().enumerate() {
        let content = texts
            .iter()
            .find(|text| text.text == *line && text.centre.x > split_x)
            .expect("the Details pane paints no line text");
        let digit = texts
            .iter()
            .find(|text| text.text == (index + 1).to_string() && text.centre.x > split_x)
            .expect("the Details pane paints no gutter digit");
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

    let widest = texts
        .iter()
        .find(|text| text.text == "10" && text.centre.x > split_x)
        .expect("the Details pane paints no two-digit number");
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

    let digit = texts
        .iter()
        .find(|text| text.text == "1" && text.centre.x > split_x)
        .expect("the Details pane paints no gutter digit");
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
    let split_x = panes_split_x(&shell);

    let first = texts
        .iter()
        .find(|text| text.text == "1" && text.centre.x > split_x)
        .expect("the Details pane paints no first line's number");
    let last = texts
        .iter()
        .find(|text| text.text == "2" && text.centre.x > split_x)
        .expect("the Details pane paints no final empty line's number");

    assert!(
        last.top > first.top,
        "the final empty line's number at {} does not sit below the first line's at {}",
        last.top,
        first.top,
    );
}
