//! The painted-output tests.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use eframe::egui::{
    Color32, CornerRadius, CursorIcon, Event, FontId, Id, Modifiers, MouseWheelUnit, PointerButton,
    Pos2, Rect, StrokeKind, TextStyle, Theme, TouchPhase, Visuals, pos2, vec2,
};
use rappel_core::{
    Bundle, Capture, CapturedContent, ContentFingerprint, FormatRole, Kind, Representation,
};

use crate::FILTER_ROW_HEIGHT;
use crate::accent_fill;
use crate::layout::{PANEL_MARGIN, SCROLL_CONTENT_MARGIN, pane_layout, panes_width};
use crate::logo::{Logo, LogoError};
use crate::view::{
    METADATA_FONT_SIZE, NO_CLIPBOARD_HISTORY, NO_MATCHES, PANE_INSET, VIEW_ONLY_EXPLANATION,
};

use super::harness::*;
use super::*;

const INFO_GLYPH: &str = "\u{f449}";
const INFO_LABEL_LINES: [&str; 15] = [
    "Global Keybind",
    "Interface Scale",
    "Left-Pane Metadata",
    "Left-Pane Width",
    "Right-Pane Visibility",
    "Right-Pane Format Inventory",
    "Right-Pane Line Numbers",
    "White-Space Hints",
    "Window Height",
    "Window Width",
    "Filtering",
    "Clear Filter Field",
    "Age Window",
    "Maximum Entry Count",
    "Total History Size Budget",
];

#[derive(Clone, Copy, Debug)]
enum RowControl {
    Keybind,
    Number,
    Segmented,
}

fn row_control_for(line: &str) -> RowControl {
    match line {
        "Global Keybind" => RowControl::Keybind,
        "Interface Scale"
        | "Left-Pane Width"
        | "Window Height"
        | "Window Width"
        | "Age Window"
        | "Maximum Entry Count"
        | "Total History Size Budget" => RowControl::Number,
        "Left-Pane Metadata"
        | "Right-Pane Visibility"
        | "Right-Pane Format Inventory"
        | "Right-Pane Line Numbers"
        | "White-Space Hints"
        | "Filtering"
        | "Clear Filter Field" => RowControl::Segmented,
        _ => panic!("no row control registered for {line:?}"),
    }
}

/// A shell whose one captured entry shows the format inventory, which ships
/// hidden.
fn shell_with_inventory_on(content: CapturedContent) -> UiShell {
    let settings = Settings {
        right_pane_inventory: true,
        ..Settings::default()
    };
    shell_with_captured_content(content, settings)
}

fn history_text_count(frame: &PaintedFrame, shell: &UiShell, content: &str) -> usize {
    let split_x = panes_split_x(shell);
    frame
        .texts
        .iter()
        .filter(|text| text.text == content && text.centre.x < split_x)
        .count()
}

/// Asserts the History pane paints exactly `expected` of the two empty-state
/// messages: one when expected is `Some`, neither when it is `None`.
fn assert_history_paints_empty_state(
    frame: &PaintedFrame,
    shell: &UiShell,
    expected: Option<&str>,
) {
    for message in [NO_CLIPBOARD_HISTORY, NO_MATCHES] {
        let count = history_text_count(frame, shell, message);
        let expected_count = usize::from(expected == Some(message));
        assert_eq!(
            count, expected_count,
            "the History pane painted {count} copies of {message:?}, expected {expected_count}"
        );
    }
}

#[test]
fn the_settings_title_is_painted_in_the_accent() {
    let (_, _, frame) = settled_settings_frame();

    let title = find_text(&frame.texts, "Settings");
    assert_eq!(title.colour, ACCENT, "the title is not in the accent");
    assert!(
        !frame
            .texts
            .iter()
            .any(|text| text.text == "Rappel Settings"),
        "the settings screen still paints the old title"
    );
    // The bundled ExtraBold face lays out a 25 px galley at 19 px; the old
    // 20 px title laid out 26 px, so this tolerance separates the two sizes.
    let height = galley_height(title);
    assert!(
        (height - 25.0).abs() <= 0.1,
        "the Settings galley is {height} px tall, not the 19 px face's 25 px"
    );
}

/// The frame's textured meshes: meshes whose vertices sample a non-empty part
/// of their texture. Untextured meshes have a degenerate zero UV rect.
fn textured_meshes(frame: &PaintedFrame) -> Vec<&PaintedMesh> {
    frame
        .meshes
        .iter()
        .filter(|mesh| mesh.uv.width() > 0.0 || mesh.uv.height() > 0.0)
        .collect()
}

/// The settings header's one textured mesh: the Logo. Panics unless the frame
/// paints exactly one textured mesh.
fn header_logo_mesh(frame: &PaintedFrame) -> &PaintedMesh {
    let textured = textured_meshes(frame);
    assert_eq!(
        textured.len(),
        1,
        "the settings frame paints {} textured meshes, not the one header Logo: {:?}",
        textured.len(),
        textured
    );
    textured[0]
}

/// The header Logo's logical geometry: full-UV canonical artwork 56 px tall
/// at the 350:184 aspect ratio, starting at the panel margin, vertically
/// centred on the title and Done, overflowing the 36 px band by 10 px each
/// way, and visible rather than clipped.
fn assert_header_logo_geometry(frame: &PaintedFrame) {
    let logo = header_logo_mesh(frame);
    assert_eq!(
        logo.uv,
        Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)),
        "the Logo does not cover the full texture"
    );
    let expected_tint = Color32::from_white_alpha(255);
    assert!(
        !logo.vertex_colours.is_empty()
            && logo
                .vertex_colours
                .iter()
                .all(|colour| *colour == expected_tint),
        "the Logo does not paint a uniform full-opacity tint {expected_tint:?}: {:?}",
        logo.vertex_colours
    );
    assert!(
        (logo.rect.height() - 56.0).abs() <= 0.01,
        "the Logo is {} px tall, not 56 px",
        logo.rect.height()
    );
    let expected_ratio = 350.0 / 184.0;
    let ratio = logo.rect.width() / logo.rect.height();
    assert!(
        (ratio - expected_ratio).abs() <= 0.001,
        "the Logo ratio {ratio} is not the canonical 350:184 ({expected_ratio})"
    );
    assert!(
        (logo.rect.left() - PANEL_MARGIN).abs() <= 0.01,
        "the Logo starts at {}, not the panel margin {PANEL_MARGIN}",
        logo.rect.left()
    );
    let title = find_text(&frame.texts, "Settings");
    let done = find_text(&frame.texts, "Done");
    assert!(
        (logo.rect.center().y - title.centre.y).abs() <= 1.0,
        "the Logo centre {} is not on the Settings centre {}",
        logo.rect.center().y,
        title.centre.y
    );
    assert!(
        (logo.rect.center().y - done.centre.y).abs() <= 1.0,
        "the Logo centre {} is not on the Done centre {}",
        logo.rect.center().y,
        done.centre.y
    );
    let band_top = PANEL_MARGIN;
    let band_bottom = band_top + FILTER_ROW_HEIGHT;
    assert!(
        (band_top - logo.rect.top() - 10.0).abs() <= 0.5,
        "the Logo top {} does not overflow 10 px above the band top {band_top}",
        logo.rect.top()
    );
    assert!(
        (logo.rect.bottom() - band_bottom - 10.0).abs() <= 0.5,
        "the Logo bottom {} does not overflow 10 px below the band bottom {band_bottom}",
        logo.rect.bottom()
    );
    assert!(
        logo.clip_rect.contains_rect(logo.rect),
        "the Logo rect {:?} is clipped by {:?}",
        logo.rect,
        logo.clip_rect
    );
}

#[test]
fn the_settings_header_paints_one_logo_mesh_in_the_band() {
    let (_, _, frame) = settled_settings_frame();

    assert_header_logo_geometry(&frame);
}

/// The title sits after the Logo's right edge with the header's fixed gap, not
/// back at the panel margin.
#[test]
fn the_settings_title_starts_after_the_logo_gap() {
    let (_, _, frame) = settled_settings_frame();
    let logo = header_logo_mesh(&frame);
    let title = find_text(&frame.texts, "Settings");

    assert!(
        (title.left - logo.rect.right() - crate::settings_view::HEADER_LOGO_GAP).abs() <= 0.5,
        "the Settings title starts at {} with a {} px gap after the Logo right edge {}",
        title.left,
        title.left - logo.rect.right(),
        logo.rect.right()
    );
    assert!(
        title.left > PANEL_MARGIN + 1.0,
        "the Settings title starts at the panel margin {} instead of after the Logo",
        title.left
    );
}

/// At one pixel ratio the settled settings frames reuse the header Logo
/// texture; a new pixel ratio rebuilds it, while the Logo's logical geometry
/// stays the same.
#[test]
fn the_settings_header_logo_texture_is_cached_and_reloads_when_the_pixel_ratio_changes() {
    let mut shell = settled_shell();
    shell.open_settings();
    let ctx = frame_context();
    let window = window_rect();

    // The Grid's first frame is a sizing pass; settle it before reading the
    // settled frames' shared texture id.
    render_frame_shapes_in_window_with_pixels_per_point(window, 1.0, &mut shell, &ctx, Vec::new());

    let first = render_frame_shapes_in_window_with_pixels_per_point(
        window,
        1.0,
        &mut shell,
        &ctx,
        Vec::new(),
    );
    let first_id = header_logo_mesh(&first).texture_id;
    let second = render_frame_shapes_in_window_with_pixels_per_point(
        window,
        1.0,
        &mut shell,
        &ctx,
        Vec::new(),
    );
    let second_id = header_logo_mesh(&second).texture_id;
    assert_eq!(
        second_id, first_id,
        "two frames at one pixel ratio rebuilt the header Logo texture"
    );

    let scaled = render_frame_shapes_in_window_with_pixels_per_point(
        window,
        2.0,
        &mut shell,
        &ctx,
        Vec::new(),
    );
    let scaled_id = header_logo_mesh(&scaled).texture_id;
    assert_ne!(
        scaled_id, first_id,
        "the header Logo texture was not rebuilt for the new pixel ratio"
    );
    assert_header_logo_geometry(&scaled);
}

/// The header Logo loads on the first settings frame, not while the normal
/// screen or splash paints, and its texture is reused across frames and
/// across closing and reopening settings.
#[test]
fn the_settings_header_logo_loads_lazily_and_is_reused() {
    let requests = Arc::new(Mutex::new(Vec::new()));
    let counting_logo = || recording_logo_into(Arc::clone(&requests));
    let ctx = frame_context();
    let window = window_rect();

    let mut splash_shell = settled_shell();
    splash_shell.header_logo = counting_logo();
    splash_shell.begin_splash_launch();
    let (splash_own_logo, splash_requests) = recording_logo();
    install_splash_logo(&mut splash_shell, splash_own_logo);
    splash_shell.logic(&ctx, FrameEvents::default());
    let splash_frame = render_frame_shapes_in_window(window, &mut splash_shell, &ctx, Vec::new());
    assert_eq!(
        *splash_requests.lock().unwrap(),
        vec![[350, 184]],
        "the splash did not load its own Logo texture"
    );
    assert!(
        !splash_frame.meshes.is_empty(),
        "the splash painted no Logo mesh"
    );
    assert!(
        requests.lock().unwrap().is_empty(),
        "the splash loaded the header Logo: {:?}",
        *requests.lock().unwrap()
    );

    let mut shell = settled_shell();
    shell.header_logo = counting_logo();
    render_frame_shapes_in_window(window, &mut shell, &ctx, Vec::new());
    assert!(
        requests.lock().unwrap().is_empty(),
        "the normal screen loaded the header Logo: {:?}",
        *requests.lock().unwrap()
    );

    shell.open_settings();
    let sizing = render_frame_shapes_in_window_with_pixels_per_point(
        window,
        1.0,
        &mut shell,
        &ctx,
        Vec::new(),
    );
    let first = render_frame_shapes_in_window_with_pixels_per_point(
        window,
        1.0,
        &mut shell,
        &ctx,
        Vec::new(),
    );
    assert_eq!(
        *requests.lock().unwrap(),
        vec![[107, 56]],
        "the first settings frame did not request the header physical size once"
    );
    let first_id = header_logo_mesh(&first).texture_id;
    assert_eq!(header_logo_mesh(&sizing).texture_id, first_id);
    assert_header_logo_geometry(&first);

    let second = render_frame_shapes_in_window_with_pixels_per_point(
        window,
        1.0,
        &mut shell,
        &ctx,
        Vec::new(),
    );
    assert_eq!(
        header_logo_mesh(&second).texture_id,
        first_id,
        "a later settings frame rebuilt the header Logo texture"
    );
    assert_eq!(
        requests.lock().unwrap().len(),
        1,
        "a later settings frame reloaded the header Logo"
    );

    shell.close_settings();
    render_frame_shapes_in_window_with_pixels_per_point(window, 1.0, &mut shell, &ctx, Vec::new());
    shell.open_settings();
    let reopen_sizing = render_frame_shapes_in_window_with_pixels_per_point(
        window,
        1.0,
        &mut shell,
        &ctx,
        Vec::new(),
    );
    let reopened = render_frame_shapes_in_window_with_pixels_per_point(
        window,
        1.0,
        &mut shell,
        &ctx,
        Vec::new(),
    );
    assert_eq!(header_logo_mesh(&reopen_sizing).texture_id, first_id);
    assert_eq!(
        header_logo_mesh(&reopened).texture_id,
        first_id,
        "reopening settings rebuilt the header Logo texture"
    );
    assert_eq!(
        *requests.lock().unwrap(),
        vec![[107, 56]],
        "reopening settings reloaded the header Logo"
    );
    assert_header_logo_geometry(&reopened);
}

/// A failed header Logo load is logged once with the neutral message and
/// never retried, and the settings header still paints Settings and Done
/// without a Logo or a panic.
#[test]
fn a_failed_settings_header_logo_logs_once_and_paints_settings_alone() {
    let mut shell = settled_shell();
    let attempts = Arc::new(AtomicUsize::new(0));
    shell.header_logo = Logo::with_loader({
        let attempts = Arc::clone(&attempts);
        move |_, _| {
            attempts.fetch_add(1, Ordering::SeqCst);
            Err(LogoError::LoadFailed("cannot rasterize".to_owned()))
        }
    });
    let (subscriber, messages) = RecordingSubscriber::new();
    let ctx = frame_context();
    let window = window_rect();

    tracing::subscriber::with_default(subscriber, || {
        shell.open_settings();
        for pixels_per_point in [1.0_f32, 1.0, 2.0, 2.0] {
            let frame = render_frame_shapes_in_window_with_pixels_per_point(
                window,
                pixels_per_point,
                &mut shell,
                &ctx,
                Vec::new(),
            );
            let textured = textured_meshes(&frame);
            assert!(
                textured.is_empty(),
                "a failed header Logo still painted a textured mesh at {pixels_per_point} ppi: {textured:?}"
            );
            let title = find_text(&frame.texts, "Settings");
            let done = find_text(&frame.texts, "Done");
            assert_eq!(
                title.colour, ACCENT,
                "the fallback title is not in the accent"
            );
            assert!(
                (title.left - (PANEL_MARGIN + crate::settings_view::HEADER_LOGO_GAP)).abs() <= 0.5,
                "the fallback title starts at {}, not the header's existing left edge",
                title.left
            );
            assert!(
                (title.centre.y - done.centre.y).abs() <= 1.0,
                "the fallback title centre {} is not on the Done centre {}",
                title.centre.y,
                done.centre.y
            );
        }
    });

    assert_eq!(
        attempts.load(Ordering::SeqCst),
        1,
        "the failed header Logo should be attempted once and never retried"
    );
    let messages = messages.lock().unwrap();
    assert_eq!(
        messages.len(),
        1,
        "the failure should log once: {messages:?}"
    );
    assert_eq!(
        messages[0], "could not load the Logo: cannot rasterize",
        "the failure log is not the neutral Logo message"
    );
}

/// The form reads top to bottom in one fixed order: Global Keybind first,
/// section headers in their fixed order, rows in their fixed order inside
/// each section with Interface Scale directly under the Display header, and
/// Restore defaults last. Every label in `order` is painted exactly once on
/// the settings screen.
#[test]
fn the_settings_rows_run_in_section_order() {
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
        "Interface Scale",
        "Left-Pane Metadata",
        "Left-Pane Width",
        "Right-Pane Visibility",
        "Right-Pane Format Inventory",
        "Right-Pane Line Numbers",
        "White-Space Hints",
        "Window Height",
        "Window Width",
        "Filtering",
        "Clear Filter Field",
        "History Limits",
        "Age Window",
        "Maximum Entry Count",
        "Total History Size Budget",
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

/// Every setting row under a section header starts one 8 px step to the right
/// of its section's title, while the section titles themselves share the
/// form's left edge.
#[test]
fn setting_rows_are_indented_past_their_section_headers() {
    let (_, _, frame) = settled_settings_frame();

    for (header, rows) in [
        (
            "Display",
            &[
                "Left-Pane Metadata",
                "Left-Pane Width",
                "Right-Pane Format Inventory",
                "Right-Pane Line Numbers",
                "Right-Pane Visibility",
                "White-Space Hints",
                "Interface Scale",
                "Window Height",
                "Window Width",
            ][..],
        ),
        ("Filtering", &["Clear Filter Field"][..]),
        (
            "History Limits",
            &[
                "Age Window",
                "Maximum Entry Count",
                "Total History Size Budget",
            ][..],
        ),
    ] {
        let title = find_text(&frame.texts, header);
        for row in rows {
            let label = find_text(&frame.texts, row);
            assert!(
                (label.left - title.left - 8.0).abs() <= 0.5,
                "the {row:?} label starts at {}, not 8 px inside its {header:?} title at {}",
                label.left,
                title.left,
            );
        }
    }
}

/// The section titles share the form's left edge, while Global Keybind's label
/// and the Restore defaults button stay there too, outside any section. The
/// Filtering selector remains on the header row rather than becoming a row.
#[test]
fn the_standalone_settings_rows_and_filtering_selector_stay_unindented() {
    let (_, _, frame) = settled_settings_frame();

    let display = find_text(&frame.texts, "Display");
    let filtering = find_text(&frame.texts, "Filtering");
    let history = find_text(&frame.texts, "History Limits");
    for title in [display, filtering, history] {
        assert!(
            (title.left - display.left).abs() <= 0.5,
            "the {:?} section title starts at {}, not the form's left edge {}",
            title.text,
            title.left,
            display.left,
        );
    }

    let keybind = find_text(&frame.texts, "Global Keybind");
    assert!(
        (keybind.left - display.left).abs() <= 0.5,
        "the Global Keybind label starts at {}, not the section titles' left edge {}",
        keybind.left,
        display.left,
    );

    let restore = find_text(&frame.texts, "Restore defaults");
    let outlines: Vec<&PaintedRect> = rects_in_band(&frame.rects, row_band(restore))
        .into_iter()
        .filter(|rect| rect.stroke_width > 0.0)
        .collect();
    assert_eq!(
        outlines.len(),
        1,
        "the Restore defaults row paints {} button outlines, not one: {outlines:?}",
        outlines.len(),
    );
    let button = outlines[0];
    assert!(
        (button.rect.left() - display.left).abs() <= 0.5,
        "the Restore defaults button starts at {}, not the section titles' left edge {}",
        button.rect.left(),
        display.left,
    );
    assert!(
        (restore.centre.x - button.rect.center().x).abs() <= 0.5,
        "the Restore defaults text is no longer centred in its button",
    );

    let filter_header_texts = texts_in_band(&frame.texts, row_band(filtering));
    for choice in ["Fuzzy", "Substring"] {
        assert!(
            filter_header_texts.iter().any(|text| text.text == choice),
            "the {choice:?} filter mode choice is no longer on the Filtering header row",
        );
    }
}

/// The fifteen named settings label lines each paint one info glyph in their
/// row, and the Display and History Limits headers and Restore defaults paint
/// none; no other text is the glyph.
#[test]
fn the_settings_screen_paints_info_glyphs_on_exactly_the_named_label_lines() {
    const EXCLUDED_LINES: [&str; 3] = ["Display", "History Limits", "Restore defaults"];

    let (_, _, frame) = settled_settings_frame();

    let painted_glyphs = frame
        .texts
        .iter()
        .filter(|text| text.text == INFO_GLYPH)
        .count();
    assert_eq!(
        painted_glyphs, 15,
        "the settings screen paints {painted_glyphs} info glyphs, not fifteen"
    );

    for line in INFO_LABEL_LINES {
        let label = find_text(&frame.texts, line);
        let glyphs: Vec<&PaintedText> = texts_in_band(&frame.texts, row_band(label))
            .into_iter()
            .filter(|text| text.text == INFO_GLYPH)
            .collect();
        assert_eq!(
            glyphs.len(),
            1,
            "the {line:?} line paints {} info glyphs, not one",
            glyphs.len()
        );
    }

    for line in EXCLUDED_LINES {
        let label = find_text(&frame.texts, line);
        let glyphs: Vec<&PaintedText> = texts_in_band(&frame.texts, row_band(label))
            .into_iter()
            .filter(|text| text.text == INFO_GLYPH)
            .collect();
        assert!(
            glyphs.is_empty(),
            "the {line:?} line paints an info glyph it must not carry: {glyphs:?}"
        );
    }
}

/// Each info glyph sits on its label's line, immediately after the label
/// text with a 4 px gap before its 16 px hit box, painted in the label's
/// proportional family and size and the active theme's weak text colour.
#[test]
fn info_glyphs_sit_inline_after_their_labels_in_the_label_font_and_weak_colour() {
    for theme in [Theme::Dark, Theme::Light] {
        let (_, ctx, frame) = settled_settings_frame_in_theme(theme);
        let weak = ctx.style_of(theme).visuals.weak_text_color();

        for line in INFO_LABEL_LINES {
            let glyph = info_glyph(&frame, line);
            let label = find_text(&frame.texts, line);
            assert!(
                (glyph.centre.y - label.centre.y).abs() <= 1.0,
                "{theme:?}: the {line:?} glyph centre {} is not on the label centre {}",
                glyph.centre.y,
                label.centre.y
            );
            let hit_left = glyph.centre.x - 8.0;
            let gap = hit_left - (label.left + label.width);
            assert!(
                (gap - 4.0).abs() <= 0.5,
                "{theme:?}: the {line:?} glyph hit box starts {gap} px after the label, not 4 px"
            );
            assert_eq!(
                glyph.font_id, label.font_id,
                "{theme:?}: the {line:?} glyph font {:?} is not the label font {:?}",
                glyph.font_id, label.font_id
            );
            let font = glyph
                .font_id
                .as_ref()
                .unwrap_or_else(|| panic!("{theme:?}: {line:?} glyph paints no font"));
            assert_eq!(
                font.family,
                eframe::egui::FontFamily::Proportional,
                "{theme:?}: the {line:?} glyph does not use the proportional family"
            );
            assert_eq!(
                glyph.colour, weak,
                "{theme:?}: the {line:?} glyph is {:?}, not the weak text colour {weak:?}",
                glyph.colour
            );
        }
    }
}

/// Hovering an info icon opens egui's anchored, non-interactive tooltip with
/// the expected text only after the default half-second delay.
#[test]
fn hovering_an_info_icon_opens_its_tooltip_only_after_the_default_delay() {
    let (mut shell, ctx) = settled_settings_shell_in_theme(Theme::Dark);
    let settled = render_frame_shapes_at_time(&mut shell, &ctx, Vec::new(), Some(0.0));
    let glyph = info_glyph(&settled, "Interface Scale");
    let hit_box = Rect::from_center_size(glyph.centre, vec2(16.0, 16.0));

    let moved = render_frame_shapes_at_time(&mut shell, &ctx, move_to(glyph.centre), Some(1.0));
    assert!(
        moved.tooltips.is_empty(),
        "moving onto the icon showed a tooltip before the delay: {:?}",
        moved.tooltips
    );
    assert_eq!(
        moved.cursor_icon,
        CursorIcon::Default,
        "hovering the icon emitted {:?}, not the arrow cursor",
        moved.cursor_icon
    );

    let early = render_frame_shapes_at_time(&mut shell, &ctx, Vec::new(), Some(1.45));
    assert!(
        early.tooltips.is_empty(),
        "the tooltip appeared 0.45 s after the move, before the default 0.5 s delay: {:?}",
        early.tooltips
    );

    render_frame_shapes_at_time(&mut shell, &ctx, Vec::new(), Some(1.6));
    let shown = render_frame_shapes_at_time(&mut shell, &ctx, Vec::new(), Some(1.61));
    assert_eq!(
        shown.tooltips.len(),
        1,
        "hovering the icon after the delay painted {} tooltip layers, not one",
        shown.tooltips.len()
    );
    let tooltip = &shown.tooltips[0];
    assert_eq!(
        tooltip
            .texts
            .iter()
            .map(|text| text.text.as_str())
            .collect::<Vec<_>>(),
        vec!["Scales the whole interface relative to its default size."],
        "the Interface Scale tooltip text is not the expected string"
    );
    assert!(
        !tooltip.interactable,
        "the tooltip layer accepts pointer interaction"
    );
    assert!(
        tooltip.texts.iter().all(|text| !text.selection_highlight),
        "the tooltip text carries a selection highlight"
    );
    assert!(
        tooltip.rect.top() >= hit_box.bottom()
            && (tooltip.rect.top() - hit_box.bottom() - 4.0).abs() <= 1.0
            && tooltip.rect.left() >= hit_box.left() - 1.0,
        "the tooltip rect {:?} is not anchored beside the icon hit box {:?}",
        tooltip.rect,
        hit_box
    );
}

/// Leaving the icon before the hover delay expires never shows its tooltip,
/// while leaving after the tooltip is open closes it.
#[test]
fn leaving_the_info_icon_before_or_after_the_delay_hides_its_tooltip() {
    let (mut shell, ctx) = settled_settings_shell_in_theme(Theme::Dark);
    let settled = render_frame_shapes_at_time(&mut shell, &ctx, Vec::new(), Some(0.0));
    let glyph = info_glyph(&settled, "Interface Scale");

    render_frame_shapes_at_time(&mut shell, &ctx, move_to(glyph.centre), Some(1.0));
    let early = render_frame_shapes_at_time(&mut shell, &ctx, Vec::new(), Some(1.3));
    assert!(
        early.tooltips.is_empty(),
        "the tooltip appeared before the delay: {:?}",
        early.tooltips
    );
    render_frame_shapes_at_time(
        &mut shell,
        &ctx,
        move_to(glyph.centre + vec2(0.0, 60.0)),
        Some(1.3),
    );
    let after_leaving_early = render_frame_shapes_at_time(&mut shell, &ctx, Vec::new(), Some(2.0));
    assert!(
        after_leaving_early.tooltips.is_empty(),
        "leaving before the delay still showed a tooltip later: {:?}",
        after_leaving_early.tooltips
    );

    let (mut shell, ctx) = settled_settings_shell_in_theme(Theme::Dark);
    let settled = render_frame_shapes_at_time(&mut shell, &ctx, Vec::new(), Some(0.0));
    let glyph = info_glyph(&settled, "Interface Scale");
    render_frame_shapes_at_time(&mut shell, &ctx, move_to(glyph.centre), Some(1.0));
    render_frame_shapes_at_time(&mut shell, &ctx, Vec::new(), Some(1.6));
    let shown = render_frame_shapes_at_time(&mut shell, &ctx, Vec::new(), Some(1.61));
    assert_eq!(
        shown.tooltips.len(),
        1,
        "the hovered icon did not show its tooltip after the delay"
    );

    let left = render_frame_shapes_at_time(
        &mut shell,
        &ctx,
        move_to(glyph.centre + vec2(0.0, 60.0)),
        Some(1.7),
    );
    assert!(
        left.tooltips.is_empty(),
        "leaving the icon after the tooltip opened did not close it: {:?}",
        left.tooltips
    );
    let later = render_frame_shapes_at_time(&mut shell, &ctx, Vec::new(), Some(1.9));
    assert!(
        later.tooltips.is_empty(),
        "the closed tooltip reappeared while the pointer was away: {:?}",
        later.tooltips
    );
}

/// Every named label line's tooltip carries its expected copy verbatim.
#[test]
fn each_info_icon_shows_the_expected_tooltip_copy_verbatim() {
    // In INFO_LABEL_LINES order.
    const EXPECTED_COPY: [&str; 15] = [
        "Global shortcut that summons or hides Rappel. Escape also hides Rappel.",
        "Scales the whole interface relative to its default size.",
        "Shows each entry's metadata line under its row in the left (history) pane.",
        "Width of the left (history) pane as a percentage of the window.",
        "Shows or hides the details pane. Showing it again restores the previous left-pane width.",
        "Lists every recorded clipboard format in the right (details) pane.",
        "Shows a line-number gutter beside text entries in the right (details) pane.",
        "Marks spaces and tabs in text entries in both left and right panes so whitespace is visible.",
        "Window height in logical pixels, independent of Interface Scale. Minimum 300 px.",
        "Window width in logical pixels, independent of Interface Scale. Minimum 500 px.",
        "\"Fuzzy\" matches characters in order and ranks by match quality. \"Substring\" matches the query as one contiguous run. Can be toggled with Ctrl+F from the main screen.",
        "\"Always\" clears the filter when the window hides. \"On Selection\" keeps it across hide events and clears it when you select an entry.",
        "Entries older than this many days are removed from history.",
        "Most entries kept in history. Older entries are evicted beyond this count.",
        "Total size limit for stored history data (RAM usage).",
    ];

    for (line, expected) in INFO_LABEL_LINES.into_iter().zip(EXPECTED_COPY) {
        let tooltip = settings_tooltip_for_line(line, Theme::Dark);
        let painted: Vec<&str> = tooltip
            .texts
            .iter()
            .map(|text| text.text.as_str())
            .collect();
        assert_eq!(
            painted,
            vec![expected],
            "the {line:?} tooltip does not carry the expected copy"
        );
    }
}

/// Hovering label text, row background, associated controls or elsewhere on
/// the settings screen never opens an info tooltip.
#[test]
fn labels_rows_controls_and_other_areas_never_open_a_tooltip() {
    let (mut shell, ctx) = settled_settings_shell_in_theme(Theme::Dark);
    let settled = render_frame_shapes_at_time(&mut shell, &ctx, Vec::new(), Some(0.0));

    let keybind_label = find_text(&settled.texts, "Global Keybind");
    let keybind_field = rects_in_band(&settled.rects, row_band(keybind_label))
        .into_iter()
        .find(|rect| rect.fill != Color32::TRANSPARENT)
        .expect("Global Keybind paints no field rect");
    let scale_label = find_text(&settled.texts, "Interface Scale");
    let scale_glyph = info_glyph(&settled, "Interface Scale");
    let scale_hit_box = Rect::from_center_size(scale_glyph.centre, vec2(16.0, 16.0));
    let scale_value = number_field_text(&settled, "Interface Scale", "100");
    let filtering = find_text(&settled.texts, "Filtering");
    let fuzzy = choice_text(&settled, "Filtering", "Fuzzy");
    let display = find_text(&settled.texts, "Display");
    let history = find_text(&settled.texts, "History Limits");
    let restore = find_text(&settled.texts, "Restore defaults");

    let hover_points = [
        ("Global Keybind label text", keybind_label.centre),
        ("Global Keybind field", keybind_field.rect.center()),
        ("Interface Scale label text", scale_label.centre),
        (
            "Interface Scale row background",
            pos2(scale_hit_box.right() + 30.0, scale_label.centre.y),
        ),
        ("Interface Scale number field", scale_value.centre),
        ("Display header", display.centre),
        ("Filtering label text", filtering.centre),
        ("Filtering selector", fuzzy.centre),
        ("History Limits header", history.centre),
        ("Restore defaults", restore.centre),
        (
            "settings header background",
            find_text(&settled.texts, "Settings").centre,
        ),
        ("outside the settings content", pos2(5.0, 5.0)),
    ];

    let mut time = 1.0;
    for (area, pos) in hover_points {
        render_frame_shapes_at_time(&mut shell, &ctx, move_to(pos), Some(time));
        let before = render_frame_shapes_at_time(&mut shell, &ctx, Vec::new(), Some(time + 0.3));
        assert!(
            before.tooltips.is_empty(),
            "hovering the {area} opened a tooltip before the delay: {:?}",
            before.tooltips
        );
        render_frame_shapes_at_time(&mut shell, &ctx, Vec::new(), Some(time + 0.6));
        let shown = render_frame_shapes_at_time(&mut shell, &ctx, Vec::new(), Some(time + 0.61));
        assert!(
            shown.tooltips.is_empty(),
            "hovering the {area} opened a tooltip: {:?}",
            shown.tooltips
        );
        time += 1.0;
    }
}

/// The keybind field's rect: the one filled 28 px tall rect on the screen.
fn keybind_field_rect(frame: &PaintedFrame) -> Rect {
    frame
        .rects
        .iter()
        .find(|rect| rect.fill != Color32::TRANSPARENT && (rect.rect.height() - 28.0).abs() <= 0.5)
        .expect("Global Keybind paints no field rect")
        .rect
}

fn settled_settings_frame_at_width(
    shell: &mut UiShell,
    ctx: &eframe::egui::Context,
    width: f32,
) -> PaintedFrame {
    let window = Rect::from_min_size(Pos2::ZERO, vec2(width, 600.0));
    render_frame_shapes_in_window(window, shell, ctx, Vec::new());
    render_frame_shapes_in_window(window, shell, ctx, Vec::new())
}

/// The 1 px outline painted around the text `label`.
fn outline_around<'a>(frame: &'a PaintedFrame, label: &str) -> &'a PaintedRect {
    let centre = find_text(&frame.texts, label).centre;
    frame
        .rects
        .iter()
        .find(|rect| rect.stroke_width == 1.0 && rect.rect.contains(centre))
        .unwrap_or_else(|| panic!("{label:?} has no outline around it"))
}

/// The keybind field holds 30 characters plus its 8 px side paddings and grows
/// no further in a wider window.
#[test]
fn the_keybind_field_is_30_characters_wide_however_wide_the_window_is() {
    let (mut shell, ctx) = settled_settings_shell_in_theme(Theme::Dark);

    for window_width in [800.0, 1600.0] {
        let frame = settled_settings_frame_at_width(&mut shell, &ctx, window_width);
        let keybind = find_text(&frame.texts, "alt+backquote");
        let char_width = keybind.width / keybind.text.chars().count() as f32;
        let field = keybind_field_rect(&frame);

        assert!(
            (field.width() - (30.0 * char_width + 16.0)).abs() <= 1.0,
            "the keybind field is {} px wide in a {window_width} px window",
            field.width()
        );
    }
}

/// A wide window puts the Filtering and History Limits sections in a second
/// column that starts level with Global Keybind and ends with Restore defaults.
#[test]
fn a_wide_window_shows_the_setting_groups_side_by_side() {
    let (mut shell, ctx) = settled_settings_shell_in_theme(Theme::Dark);
    let frame = settled_settings_frame_at_width(&mut shell, &ctx, 1200.0);
    let text = |name| find_text(&frame.texts, name);

    let filtering = text("Filtering");
    assert!(
        (filtering.centre.y - text("Global Keybind").centre.y).abs() <= 1.0,
        "the second column does not start level with Global Keybind"
    );
    assert!(
        filtering.left > keybind_field_rect(&frame).right(),
        "the second column overlaps the first"
    );
    assert_eq!(text("History Limits").left, filtering.left);

    let button = outline_around(&frame, "Restore defaults");
    assert!(
        (button.rect.left() - filtering.left).abs() <= 0.5,
        "Restore defaults is not in the second column"
    );
    assert!(button.rect.top() > text("Total History Size Budget").centre.y);
}

/// The narrowest window with side-by-side groups still fits every control: the
/// capture placeholder is whole and the widest selector is inside the form.
#[test]
fn the_narrowest_side_by_side_settings_fit_their_controls() {
    let (mut shell, ctx) = settled_settings_shell_in_theme(Theme::Dark);
    let stacked = settled_settings_frame_at_width(&mut shell, &ctx, 840.0);
    assert!(
        find_text(&stacked.texts, "Filtering").centre.y
            > find_text(&stacked.texts, "Window Width").centre.y,
        "the groups are side by side at 840 px"
    );

    shell.capturing_keybind = true;
    let frame = settled_settings_frame_at_width(&mut shell, &ctx, 845.0);
    let filtering = find_text(&frame.texts, "Filtering");
    assert!(
        (filtering.centre.y - find_text(&frame.texts, "Global Keybind").centre.y).abs() <= 1.0,
        "the groups are stacked at 845 px"
    );
    assert!(!find_text(&frame.texts, KEYBIND_CAPTURE_PLACEHOLDER).elided);
    let field = keybind_field_rect(&frame);
    let keybind_label = find_text(&frame.texts, "Global Keybind");
    assert!(
        field.top() > keybind_label.centre.y,
        "the field is not below"
    );
    assert!((field.left() - keybind_label.left).abs() <= 0.5);
    assert!(field.right() < filtering.left);
    let unit = frame
        .texts
        .iter()
        .filter(|text| text.text == "px")
        .map(|text| text.left + text.width)
        .fold(0.0, f32::max);
    assert!(
        unit > 0.0 && unit < filtering.left,
        "a number field's unit overruns the first group"
    );
    let selector = outline_around(&frame, "On Selection");
    assert!(
        selector.rect.right() <= 845.0 - PANEL_MARGIN - SCROLL_CONTENT_MARGIN,
        "the widest selector {:?} overruns the form",
        selector.rect
    );
}

/// Scrolled to its end, the form leaves only its 8 px bottom margin below the
/// lowest control in both arrangements.
#[test]
fn the_settings_form_scrolls_no_further_than_its_bottom_margin() {
    for (width, side_by_side) in [(800.0, false), (1200.0, true)] {
        let (mut shell, ctx) = settled_settings_shell_in_theme(Theme::Dark);
        let window = Rect::from_min_size(Pos2::ZERO, vec2(width, 300.0));
        let scroll = vec![
            Event::PointerMoved(window.center()),
            Event::MouseWheel {
                unit: MouseWheelUnit::Point,
                delta: vec2(0.0, -5000.0),
                phase: eframe::egui::TouchPhase::Move,
                source: eframe::egui::MouseWheelSource::Unknown,
                modifiers: Modifiers::NONE,
            },
        ];
        render_frame_shapes_in_window(window, &mut shell, &ctx, Vec::new());
        render_frame_shapes_in_window(window, &mut shell, &ctx, scroll);
        for _ in 0..60 {
            render_frame_shapes_in_window(window, &mut shell, &ctx, Vec::new());
        }
        let frame = render_frame_shapes_in_window(window, &mut shell, &ctx, Vec::new());

        let lowest = if side_by_side {
            let value = number_field_text(&frame, "Window Width", "800").centre;
            number_field_rect_at(&frame, "Window Width", value)
        } else {
            outline_around(&frame, "Restore defaults")
        };
        let gap = lowest.clip_rect.bottom() - lowest.rect.bottom();
        assert!(
            (gap - 8.0).abs() <= 1.0,
            "the form ends {gap} px above its viewport in a {width} px window"
        );
    }
}

/// Stacked groups are separate grids, but their controls share one left edge.
#[test]
fn stacked_setting_groups_line_up_their_controls() {
    let (mut shell, ctx) = settled_settings_shell_in_theme(Theme::Dark);
    let frame = settled_settings_frame_at_width(&mut shell, &ctx, 800.0);

    let display = settings_container(&frame, "Left-Pane Metadata").rect;
    let filtering = settings_container(&frame, "Clear Filter Field").rect;
    assert_eq!(display.left(), filtering.left());
    assert_eq!(display.left(), keybind_field_rect(&frame).left());
}

/// Editing the window width can switch the arrangement mid-edit, so the
/// focused control must stay focused and visible in the very next frame.
#[test]
fn switching_the_settings_arrangement_keeps_focus_and_never_blanks() {
    let (mut shell, ctx) = settled_settings_shell_in_theme(Theme::Dark);
    let frame = settled_settings_frame_at_width(&mut shell, &ctx, 800.0);

    for (line, value) in [("Window Width", "800"), ("Maximum Entry Count", "1000")] {
        let narrow = Rect::from_min_size(Pos2::ZERO, vec2(800.0, 600.0));
        let field = number_field_text(&frame, line, value).centre;
        render_frame_shapes_in_window(narrow, &mut shell, &ctx, click_at(field));
        render_frame_shapes_in_window(narrow, &mut shell, &ctx, Vec::new());
        let focused = ctx.memory(|memory| memory.focused());
        assert!(focused.is_some(), "clicking {line:?} focused nothing");

        for width in [1200.0, 800.0] {
            let window = Rect::from_min_size(Pos2::ZERO, vec2(width, 600.0));
            let switched = render_frame_shapes_in_window(window, &mut shell, &ctx, Vec::new());
            find_text(&switched.texts, line);
            let value_centre = number_field_text(&switched, line, value).centre;
            assert!(
                accent_stroked_rects_in_row(&switched, line)
                    .iter()
                    .any(|border| border.rect.contains(value_centre)),
                "{line:?} paints no focus border at {width} px"
            );
            assert_eq!(
                ctx.memory(|memory| memory.focused()),
                focused,
                "{line:?} lost focus switching to {width} px"
            );
        }
    }
}

/// A failed keybind keeps its placeholder inside the field and its message
/// beside it, in view down to the narrowest window.
#[test]
fn a_failed_keybind_paints_required_beside_the_field_without_overlap() {
    let (mut shell, ctx) = settled_settings_shell_in_theme(Theme::Dark);
    shell.report_keybind_registration(KeybindRegistration::Failed);

    for window_width in [500.0, 800.0, 845.0] {
        let frame = settled_settings_frame_at_width(&mut shell, &ctx, window_width);
        let field = keybind_field_rect(&frame);
        let placeholder = find_text(&frame.texts, KEYBIND_CAPTURE_PLACEHOLDER);
        let required = find_text(&frame.texts, "Required");

        assert!(
            placeholder.left + placeholder.width <= field.right(),
            "the placeholder overruns the field at {window_width} px"
        );
        assert!(
            required.left >= field.right(),
            "the message overlaps the field at {window_width} px"
        );
        assert!(
            required.left + required.width <= required.clip_rect.right(),
            "the message is clipped at {window_width} px"
        );
        assert_eq!(
            placeholder.elided,
            window_width < 800.0,
            "unexpected placeholder elision at {window_width} px"
        );
    }
}

/// A keybind longer than the field is elided inside it.
#[test]
fn a_keybind_longer_than_the_field_is_elided_inside_it() {
    let keybind: Keybind = "ctrl+alt+shift+win+mediatrackprevious"
        .parse()
        .expect("a valid keybind");
    let (_, _, frame) = settled_settings_frame_with(Settings {
        keybind,
        ..Settings::default()
    });

    let text = find_text(&frame.texts, &keybind.to_string());
    assert!(text.elided, "the long keybind is not elided");
    assert!(
        text.left + text.width <= keybind_field_rect(&frame).right(),
        "the long keybind overruns its field"
    );
}

/// The icon's pointer target is the padded 16 px square centred on the
/// glyph: points inside it open the tooltip and points just outside do not.
#[test]
fn an_info_icon_hit_target_is_the_16_px_square_around_its_glyph() {
    let (mut shell, ctx) = settled_settings_shell_in_theme(Theme::Dark);
    let settled = render_frame_shapes_at_time(&mut shell, &ctx, Vec::new(), Some(0.0));
    let glyph = info_glyph(&settled, "Interface Scale");
    let centre = glyph.centre;

    let inside = [
        centre,
        centre + vec2(7.5, 0.0),
        centre + vec2(-7.5, 0.0),
        centre + vec2(0.0, 7.5),
        centre + vec2(0.0, -7.5),
        centre + vec2(7.5, 7.5),
        centre + vec2(-7.5, -7.5),
    ];
    for point in inside {
        let tooltips = settings_tooltips_after_hover_at(point, Theme::Dark);
        assert_eq!(
            tooltips.len(),
            1,
            "hovering {point:?}, inside the hit box around {centre:?}, painted {} tooltips, not one",
            tooltips.len()
        );
    }

    let outside = [
        centre + vec2(8.5, 0.0),
        centre + vec2(-8.5, 0.0),
        centre + vec2(0.0, 8.5),
        centre + vec2(0.0, -8.5),
        centre + vec2(8.5, 8.5),
        centre + vec2(-8.5, -8.5),
    ];
    for point in outside {
        let tooltips = settings_tooltips_after_hover_at(point, Theme::Dark);
        assert!(
            tooltips.is_empty(),
            "hovering {point:?}, outside the hit box around {centre:?}, painted a tooltip: {:?}",
            tooltips
        );
    }
}

/// Hovering an icon keeps its weak text colour, paints no hover fill or
/// accent, and leaves the cursor as the default arrow in both themes.
#[test]
fn hovering_an_info_icon_keeps_its_weak_colour_and_paints_no_hover_feedback() {
    for theme in [Theme::Dark, Theme::Light] {
        let (mut shell, ctx) = settled_settings_shell_in_theme(theme);
        let settled = render_frame_shapes_at_time(&mut shell, &ctx, Vec::new(), Some(0.0));
        let weak = ctx.style_of(theme).visuals.weak_text_color();
        let glyph = info_glyph(&settled, "Interface Scale");
        let label = find_text(&settled.texts, "Interface Scale");
        let hit_box = Rect::from_center_size(glyph.centre, vec2(16.0, 16.0));

        let hovered =
            render_frame_shapes_at_time(&mut shell, &ctx, move_to(glyph.centre), Some(1.0));
        assert_eq!(
            hovered.cursor_icon,
            CursorIcon::Default,
            "{theme:?}: hovering the icon emitted {:?}, not the arrow cursor",
            hovered.cursor_icon
        );
        let hovered_glyph = info_glyph(&hovered, "Interface Scale");
        assert_eq!(
            hovered_glyph.colour, weak,
            "{theme:?}: the hovered glyph is {:?}, not the weak text colour {weak:?}",
            hovered_glyph.colour
        );
        assert_eq!(
            hovered_glyph.colour, glyph.colour,
            "{theme:?}: hovering changed the glyph colour"
        );
        assert_no_icon_hover_paint(&hovered, label, hit_box, theme);

        render_frame_shapes_at_time(&mut shell, &ctx, Vec::new(), Some(1.6));
        let shown = render_frame_shapes_at_time(&mut shell, &ctx, Vec::new(), Some(1.61));
        assert_eq!(
            shown.tooltips.len(),
            1,
            "{theme:?}: the hovered icon did not show its tooltip"
        );
        let shown_glyph = info_glyph(&shown, "Interface Scale");
        assert_eq!(
            shown_glyph.colour, weak,
            "{theme:?}: the glyph changed colour while its tooltip was open"
        );
        assert_no_icon_hover_paint(&shown, label, hit_box, theme);
    }
}

/// The long Filtering tooltip wraps at egui's default 500 px maximum width.
#[test]
fn the_filtering_tooltip_wraps_at_the_default_maximum_width() {
    let tooltip = settings_tooltip_for_line("Filtering", Theme::Dark);
    assert!(
        tooltip.rect.width() <= 500.0 + 16.0,
        "the Filtering tooltip area is {} px wide, past the default 500 px maximum width plus its frame",
        tooltip.rect.width()
    );
    let text = tooltip
        .texts
        .iter()
        .find(|text| text.text.starts_with("\"Fuzzy\""))
        .expect("the Filtering tooltip paints no expected Fuzzy text");
    assert!(
        text.width <= 500.0 + 0.5,
        "the Filtering tooltip text is {} px wide, past the default 500 px maximum",
        text.width
    );
    assert!(
        text.width > 450.0,
        "the Filtering tooltip text is only {} px wide, not wrapping near the default 500 px maximum",
        text.width
    );
    assert!(
        text.rows > 1,
        "the long Filtering tooltip painted on one unwrapped row"
    );
    assert!(
        !text.selection_highlight,
        "the Filtering tooltip text carries a selection highlight"
    );
}

/// Clicking, Enter or Space on an info icon changes no setting, draft,
/// validation, persistence, capture or navigation, and settings stays open.
#[test]
fn activating_an_info_icon_is_inert() {
    let (_dir, path, mut shell, ctx, frame) = settings_screen_with_invalid_window_width();
    let before = settings_screen_state(&shell, &path);

    for line in INFO_LABEL_LINES {
        let glyph = info_glyph(&frame, line);
        render_frame_shapes(&mut shell, &ctx, click_at(glyph.centre));
        assert_eq!(
            settings_screen_state(&shell, &path),
            before,
            "clicking the {line:?} info icon changed settings-screen state"
        );
        for key in [eframe::egui::Key::Enter, eframe::egui::Key::Space] {
            render_frame_shapes(&mut shell, &ctx, key_event(key));
            assert_eq!(
                settings_screen_state(&shell, &path),
                before,
                "{key:?} on the {line:?} info icon changed settings-screen state"
            );
        }
    }
}

/// Keyboard Tab walks every info icon and then its own row's control, in
/// label-line order: the keybind field, each number field, and each segmented
/// selector. Focusing an icon paints its glyph in the accent and shows its
/// tooltip; moving to the control focuses the control and closes the tooltip.
#[test]
fn keyboard_tab_order_visits_each_info_icon_immediately_before_its_control() {
    let (mut shell, ctx) = settled_settings_shell_in_theme(Theme::Dark);
    let mut time = 0.0;

    let (done, next) = tab_and_settle(&mut shell, &ctx, time);
    time = next;
    let focused_icons = focused_info_lines(&done);
    assert!(
        focused_icons.is_empty(),
        "the first Tab stop is an info icon before the header Done button: {focused_icons:?}"
    );

    for line in INFO_LABEL_LINES {
        let control = row_control_for(line);
        let (icon, next) = tab_and_settle(&mut shell, &ctx, time);
        time = next;
        let focused_icons = focused_info_lines(&icon);
        assert_eq!(
            focused_icons,
            vec![line],
            "Tab did not focus the {line:?} info icon: focused icons {focused_icons:?}"
        );
        assert_eq!(
            icon.tooltips.len(),
            1,
            "focusing the {line:?} info icon painted {} tooltips, not one",
            icon.tooltips.len()
        );

        let (control_frame, next) = tab_and_settle(&mut shell, &ctx, time);
        time = next;
        let focused_icons = focused_info_lines(&control_frame);
        assert!(
            focused_icons.is_empty(),
            "Tab from the {line:?} icon left an info icon focused: {focused_icons:?}"
        );
        assert!(
            control_frame.tooltips.is_empty(),
            "tabbing from the {line:?} icon to its control left its tooltip open: {:?}",
            control_frame.tooltips
        );
        assert_row_control_focused(&control_frame, &ctx, line, control);

        if matches!(control, RowControl::Segmented) {
            let (second_segment, next) = tab_and_settle(&mut shell, &ctx, time);
            time = next;
            let focused_icons = focused_info_lines(&second_segment);
            assert!(
                focused_icons.is_empty(),
                "Tab within the {line:?} selector focused an info icon: {focused_icons:?}"
            );
            assert_row_control_focused(&second_segment, &ctx, line, control);
        }
    }
}

/// Focusing an info icon paints its glyph in the accent colour and draws no
/// outline or fill over its padded 16 px hit box, in both light and dark themes.
#[test]
fn focusing_an_info_icon_paints_its_glyph_in_the_accent_without_an_outline_in_both_themes() {
    for theme in [Theme::Dark, Theme::Light] {
        let (mut shell, ctx) = settled_settings_shell_in_theme(theme);
        let settled = render_frame_shapes_at_time(&mut shell, &ctx, Vec::new(), Some(0.0));
        let hit_box = icon_hit_box(&settled, "Global Keybind");
        let weak = ctx.style_of(theme).visuals.weak_text_color();

        let (_, time) = tab_and_settle(&mut shell, &ctx, 0.0);
        let (focused, _) = tab_and_settle(&mut shell, &ctx, time);
        assert_eq!(
            focused_info_lines(&focused),
            vec!["Global Keybind"],
            "{theme:?}: tabbing did not focus the Global Keybind info icon"
        );

        let focused_glyph = info_glyph(&focused, "Global Keybind");
        assert_eq!(
            focused_glyph.colour, ACCENT,
            "{theme:?}: the focused glyph is {:?}, not the accent {ACCENT:?}",
            focused_glyph.colour
        );
        assert_ne!(
            focused_glyph.colour, weak,
            "{theme:?}: the focused glyph kept the weak text colour {weak:?}"
        );

        let painted = icon_painted_rects(&focused, "Global Keybind");
        assert!(
            painted.is_empty(),
            "{theme:?}: focusing the icon painted rects over its hit box {hit_box:?}: {painted:?}"
        );
    }
}

/// Focusing an info icon opens its tooltip immediately, without waiting for
/// the hover delay, and keeps it open while focus remains even after the
/// pointer moves away; tabbing away or pressing Escape closes it.
#[test]
fn focusing_an_info_icon_opens_its_tooltip_immediately_and_keeps_it_until_focus_leaves() {
    const GLOBAL_KEYBIND_TOOLTIP: &str =
        "Global shortcut that summons or hides Rappel. Escape also hides Rappel.";

    let (mut shell, ctx) = settled_settings_shell_in_theme(Theme::Dark);
    let (_, time) = tab_and_settle(&mut shell, &ctx, 0.0);
    let (icon, time) = tab_and_settle(&mut shell, &ctx, time);
    assert_eq!(
        focused_info_lines(&icon),
        vec!["Global Keybind"],
        "tabbing did not focus the Global Keybind info icon"
    );
    let shown = render_frame_shapes_at_time(&mut shell, &ctx, Vec::new(), Some(time));
    assert_eq!(
        shown.tooltips.len(),
        1,
        "focusing the icon did not paint one tooltip immediately: {:?}",
        shown.tooltips
    );
    assert_eq!(
        tooltip_texts(&shown.tooltips[0]),
        vec![GLOBAL_KEYBIND_TOOLTIP],
        "the focused icon's tooltip text is not the Global Keybind copy"
    );
    assert!(
        !shown.tooltips[0].interactable,
        "the focus tooltip layer accepts pointer interaction"
    );

    let moved = render_frame_shapes_at_time(&mut shell, &ctx, move_to(pos2(5.0, 5.0)), Some(0.5));
    assert_eq!(
        focused_info_lines(&moved),
        vec!["Global Keybind"],
        "moving the pointer away moved focus off the info icon"
    );
    assert_eq!(
        moved.tooltips.len(),
        1,
        "moving the pointer away closed the focus tooltip: {:?}",
        moved.tooltips
    );
    assert_eq!(
        tooltip_texts(&moved.tooltips[0]),
        vec![GLOBAL_KEYBIND_TOOLTIP],
        "the focus tooltip text changed after the pointer moved away"
    );
    let later = render_frame_shapes_at_time(&mut shell, &ctx, Vec::new(), Some(3.0));
    assert_eq!(
        later.tooltips.len(),
        1,
        "the focus tooltip did not stay open while the icon kept focus: {:?}",
        later.tooltips
    );
    assert_eq!(
        tooltip_texts(&later.tooltips[0]),
        vec![GLOBAL_KEYBIND_TOOLTIP],
        "the focus tooltip text changed while the icon kept focus"
    );

    let tabbed_away = render_frame_shapes_at_time(
        &mut shell,
        &ctx,
        key_event(eframe::egui::Key::Tab),
        Some(3.1),
    );
    assert!(
        focused_info_lines(&tabbed_away).is_empty(),
        "Tab from the icon left an info icon focused"
    );
    assert!(
        tabbed_away.tooltips.is_empty(),
        "tabbing to the next control did not close the focus tooltip: {:?}",
        tabbed_away.tooltips
    );
    assert_row_control_focused(&tabbed_away, &ctx, "Global Keybind", RowControl::Keybind);

    let (mut shell, ctx) = settled_settings_shell_in_theme(Theme::Dark);
    let (_, time) = tab_and_settle(&mut shell, &ctx, 0.0);
    let (icon, time) = tab_and_settle(&mut shell, &ctx, time);
    assert_eq!(
        focused_info_lines(&icon),
        vec!["Global Keybind"],
        "tabbing did not focus the Global Keybind info icon before Escape"
    );
    let shown = render_frame_shapes_at_time(&mut shell, &ctx, Vec::new(), Some(time));
    assert_eq!(
        shown.tooltips.len(),
        1,
        "focusing the icon did not show its tooltip before Escape"
    );
    let escaped = render_frame_shapes_at_time(
        &mut shell,
        &ctx,
        key_event(eframe::egui::Key::Escape),
        Some(time + 0.01),
    );
    let after_escape = render_frame_shapes_at_time(&mut shell, &ctx, Vec::new(), Some(time + 0.02));
    assert!(
        focused_info_lines(&escaped).is_empty(),
        "Escape left the info icon focused"
    );
    assert!(
        escaped.tooltips.is_empty(),
        "Escape did not close the focus tooltip: {:?}",
        escaped.tooltips
    );
    assert!(
        after_escape.tooltips.is_empty(),
        "the closed focus tooltip reappeared after Escape: {:?}",
        after_escape.tooltips
    );
}

/// Enter, Space and clicking on an info icon that has keyboard focus change
/// no setting, draft, validation, persistence, capture or navigation, and the
/// settings screen stays open.
#[test]
fn activating_a_focused_info_icon_is_inert() {
    let (_dir, path, mut shell, ctx, _) = settings_screen_with_invalid_window_width();
    let before = settings_screen_state(&shell, &path);
    let mut time = 0.0;

    let (_, next) = tab_and_settle(&mut shell, &ctx, time);
    time = next;
    for line in INFO_LABEL_LINES {
        let control = row_control_for(line);
        let (focused, next) = tab_and_settle(&mut shell, &ctx, time);
        time = next;
        assert_eq!(
            focused_info_lines(&focused),
            vec![line],
            "Tab did not focus the {line:?} info icon"
        );
        let glyph_centre = info_glyph(&focused, line).centre;

        for key in [eframe::egui::Key::Enter, eframe::egui::Key::Space] {
            render_frame_shapes_at_time(&mut shell, &ctx, key_event(key), Some(time));
            time += 0.01;
            assert_eq!(
                settings_screen_state(&shell, &path),
                before,
                "{key:?} on the focused {line:?} info icon changed settings-screen state"
            );
        }

        render_frame_shapes_at_time(&mut shell, &ctx, click_at(glyph_centre), Some(time));
        time += 0.01;
        assert_eq!(
            settings_screen_state(&shell, &path),
            before,
            "clicking the focused {line:?} info icon changed settings-screen state"
        );

        let (_, next) = tab_and_settle(&mut shell, &ctx, time);
        time = next;
        if matches!(control, RowControl::Segmented) {
            let (_, next) = tab_and_settle(&mut shell, &ctx, time);
            time = next;
        }
    }
}

/// The Interface Scale row shows its stored percent and unit between the
/// Display header and Left-Pane Metadata.
#[test]
fn the_interface_scale_row_shows_its_percent_between_display_and_left_pane_metadata() {
    let (_, _, frame) = settled_settings_frame();

    let label = find_text(&frame.texts, "Interface Scale");
    let row_texts = texts_in_band(&frame.texts, row_band(label));
    assert!(
        row_texts.iter().any(|text| text.text == "%"),
        "the Interface Scale row paints no percent unit: {row_texts:?}"
    );
    assert!(
        row_texts.iter().any(|text| text.text == "100"),
        "the Interface Scale row paints no default 100 value: {row_texts:?}"
    );

    let display = find_text(&frame.texts, "Display");
    let metadata = find_text(&frame.texts, "Left-Pane Metadata");
    assert!(
        display.centre.y < label.centre.y && label.centre.y < metadata.centre.y,
        "Interface Scale at {} is not between Display at {} and Left-Pane Metadata at {}",
        label.centre.y,
        display.centre.y,
        metadata.centre.y,
    );
}

#[test]
fn hovering_an_unfocused_number_field_emits_the_default_cursor() {
    let (mut shell, ctx, settled) = settled_settings_frame();
    let field = number_field_text(&settled, "Left-Pane Width", "35");
    let pos = field.centre;

    let hovered = render_frame_shapes(&mut shell, &ctx, move_to(pos));

    assert_eq!(
        hovered.cursor_icon,
        CursorIcon::Default,
        "hovering an unfocused number field emitted {:?}, not the default arrow",
        hovered.cursor_icon
    );
}

#[test]
fn a_focused_editing_number_field_emits_the_text_cursor_while_clicking_selects_all() {
    let (mut shell, ctx, settled) = settled_settings_frame();
    let field = number_field_text(&settled, "Left-Pane Width", "35");
    let pos = field.centre;

    let clicked = render_frame_shapes(&mut shell, &ctx, click_at(pos));
    assert_eq!(
        clicked.cursor_icon,
        CursorIcon::Default,
        "the click frame emitted {:?}, not the default arrow",
        clicked.cursor_icon
    );

    let editing = render_frame_shapes(&mut shell, &ctx, move_to(pos));
    assert_eq!(
        editing.cursor_icon,
        CursorIcon::Text,
        "an editing number field emitted {:?}, not the text cursor",
        editing.cursor_icon
    );

    let copied = copied_texts(&mut shell, &ctx, vec![Event::Copy]);
    assert_eq!(
        copied,
        vec!["35".to_owned()],
        "clicking the number field did not select its whole value"
    );
}

/// A focused settings number field paints its selected digits in the active
/// theme's selection stroke colour over the theme's selection fill, never the
/// accent or a hardcoded white, in both themes.
#[test]
fn a_focused_number_field_selects_digits_with_the_active_theme_selection_colours() {
    for theme in [Theme::Dark, Theme::Light] {
        let (mut shell, ctx, settled) = settled_settings_frame_in_theme(theme);
        let style = ctx.style_of(theme);
        let field = number_field_text(&settled, "Left-Pane Width", "35");
        let pos = field.centre;

        render_frame_shapes(&mut shell, &ctx, click_at(pos));
        let editing = render_frame_shapes(&mut shell, &ctx, move_to(pos));
        assert_selected_digits_use_theme_selection(&editing, theme, &style.visuals);
    }
}

/// A focused settings number field paints one accent focus border at its
/// existing rect and corner radius, with no selection-coloured active frame
/// border, in both themes.
#[test]
fn a_focused_number_field_paints_one_accent_focus_border_without_shifting() {
    for theme in [Theme::Dark, Theme::Light] {
        let (mut shell, ctx, settled) = settled_settings_frame_in_theme(theme);
        let style = ctx.style_of(theme);
        let expected_radius = style.visuals.widgets.active.corner_radius;
        let selection_colour = style.visuals.selection.stroke.color;
        let field = number_field_text(&settled, "Left-Pane Width", "35");
        let pos = field.centre;
        let row = find_text(&settled.texts, "Left-Pane Width");
        let band = row_band(row);
        let settled_rect = number_field_rect_at(&settled, "Left-Pane Width", pos).rect;

        render_frame_shapes(&mut shell, &ctx, click_at(pos));
        let editing = render_frame_shapes(&mut shell, &ctx, move_to(pos));

        let bordered: Vec<&PaintedRect> = rects_in_band(&editing.rects, band)
            .into_iter()
            .filter(|rect| rect.stroke_width > 0.0)
            .collect();
        assert_eq!(
            bordered.len(),
            1,
            "{theme:?}: the focused row paints {} borders, not one: {bordered:?}",
            bordered.len()
        );
        let border = bordered[0];
        assert_eq!(
            border.stroke_color, ACCENT,
            "{theme:?}: the focused number field border is {:?}, not the accent",
            border.stroke_color
        );
        assert_ne!(
            border.stroke_color, selection_colour,
            "{theme:?}: the focus border uses the selection stroke colour"
        );
        assert_eq!(
            border.stroke_width, 1.0,
            "{theme:?}: the focus border is {} px, not 1 px",
            border.stroke_width
        );
        assert_eq!(
            border.corner_radius, expected_radius,
            "{theme:?}: the focus border corner radius is {:?}, not the active widget radius {expected_radius:?}",
            border.corner_radius
        );
        let editing_rect = number_field_rect_at(&editing, "Left-Pane Width", pos).rect;
        assert_eq!(
            border.rect, editing_rect,
            "{theme:?}: the focus border rect {:?} does not match the field rect {editing_rect:?}",
            border.rect
        );
        assert!(
            (editing_rect.left() - settled_rect.left()).abs() <= 0.01
                && (editing_rect.top() - settled_rect.top()).abs() <= 0.01
                && (editing_rect.width() - settled_rect.width()).abs() <= 0.01
                && (editing_rect.bottom() - settled_rect.bottom()).abs() <= 0.5,
            "{theme:?}: focusing shifted the number field rect from {settled_rect:?} to {editing_rect:?}"
        );

        assert_selected_digits_use_theme_selection(&editing, theme, &style.visuals);
    }
}

#[test]
fn dragging_an_unfocused_number_field_is_inert_and_keeps_the_default_cursor() {
    let (mut shell, ctx, settled) = settled_settings_frame();
    let field = number_field_text(&settled, "Window Width", "800");
    let pos = field.centre;
    let before_settings = shell.settings().clone();
    let before_draft = shell.settings_form.draft(NumberField::WindowWidth);
    let drag_to = pos2(pos.x + 20.0, pos.y);

    let press = render_frame_shapes(&mut shell, &ctx, press_at(pos));
    assert_eq!(
        press.cursor_icon,
        CursorIcon::Default,
        "pressing an unfocused number field emitted {:?}, not the default arrow",
        press.cursor_icon
    );

    let dragged = render_frame_shapes(&mut shell, &ctx, vec![Event::PointerMoved(drag_to)]);
    assert_eq!(
        dragged.cursor_icon,
        CursorIcon::Default,
        "dragging an unfocused number field emitted {:?}, not the default arrow",
        dragged.cursor_icon
    );
    assert_eq!(
        shell.settings_form.draft(NumberField::WindowWidth),
        before_draft,
        "dragging an unfocused number field changed the draft"
    );
    assert_eq!(
        shell.settings(),
        &before_settings,
        "dragging an unfocused number field changed the settings"
    );

    let released = render_frame_shapes(&mut shell, &ctx, release_at(drag_to));
    assert_eq!(
        released.cursor_icon,
        CursorIcon::Default,
        "releasing an unfocused number field drag emitted {:?}, not the default arrow",
        released.cursor_icon
    );
    assert_eq!(
        shell.settings_form.draft(NumberField::WindowWidth),
        before_draft,
        "releasing a number field drag changed the draft"
    );
    assert_eq!(
        shell.settings(),
        &before_settings,
        "releasing a number field drag changed the settings"
    );
}

#[test]
fn a_number_field_keeps_its_width_geometry_and_hover_feedback() {
    let (mut shell, ctx, settled) = settled_settings_frame();
    let field = number_field_text(&settled, "Left-Pane Width", "35");
    let pos = field.centre;
    let settled_rect = number_field_rect_at(&settled, "Left-Pane Width", pos).rect;
    let settled_fill = number_field_rect_at(&settled, "Left-Pane Width", pos).fill;

    assert!(
        (settled_rect.width() - 92.0).abs() <= 0.01,
        "the number field is {} px wide, not 92 px",
        settled_rect.width()
    );

    let hovered = render_frame_shapes(&mut shell, &ctx, move_to(pos));
    let hovered_field = number_field_rect_at(&hovered, "Left-Pane Width", pos);
    assert_eq!(
        hovered_field.rect, settled_rect,
        "hovering moved or resized the number field"
    );
    assert_ne!(
        hovered_field.fill, settled_fill,
        "hovering no longer paints the number field's hover fill"
    );
    assert_one_accent_border(
        &hovered,
        "Left-Pane Width",
        hovered_field.rect,
        "hovering the number field",
    );

    let away = render_frame_shapes(&mut shell, &ctx, move_to(pos2(5.0, 5.0)));
    let away_field = number_field_rect_at(&away, "Left-Pane Width", pos);
    assert_eq!(
        away_field.fill, settled_fill,
        "leaving the number field did not clear its hover fill"
    );
    assert_eq!(
        away_field.stroke_width, 0.0,
        "leaving the number field did not clear its hover border"
    );

    let clicked = render_frame_shapes(&mut shell, &ctx, click_at(pos));
    let clicked_rect = number_field_rect_at(&clicked, "Left-Pane Width", pos).rect;
    let editing = render_frame_shapes(&mut shell, &ctx, move_to(pos));
    let editing_rect = number_field_rect_at(&editing, "Left-Pane Width", pos).rect;
    for (state, rect) in [("clicked", clicked_rect), ("editing", editing_rect)] {
        assert!(
            (rect.width() - 92.0).abs() <= 0.01,
            "the {state} number field is {} px wide, not 92 px",
            rect.width()
        );
        assert!(
            (rect.left() - settled_rect.left()).abs() <= 0.01
                && (rect.top() - settled_rect.top()).abs() <= 0.01
                && (rect.bottom() - settled_rect.bottom()).abs() <= 0.5,
            "the {state} number field rect {rect:?} shifted from {settled_rect:?}"
        );
    }
}

/// Hovering a number field keeps the theme's lighter hovered fill, paints a
/// 1 px accent border, and never uses the text-edit extreme background, in
/// both themes.
#[test]
fn hovering_a_number_field_uses_the_hover_fill_with_an_accent_border_in_both_themes() {
    for theme in [Theme::Dark, Theme::Light] {
        let (mut shell, ctx, settled) = settled_settings_frame_in_theme(theme);
        let visuals = ctx.style_of(theme).visuals.clone();
        let field = number_field_text(&settled, "Left-Pane Width", "35");
        let pos = field.centre;
        let settled_fill = number_field_rect_at(&settled, "Left-Pane Width", pos).fill;
        assert_eq!(
            settled_fill, visuals.widgets.inactive.weak_bg_fill,
            "{theme:?}: the resting field fill is {settled_fill:?}, not the inactive widget fill"
        );

        let hovered = render_frame_shapes(&mut shell, &ctx, move_to(pos));
        let hovered_field = number_field_rect_at(&hovered, "Left-Pane Width", pos);
        assert_eq!(
            hovered_field.fill, visuals.widgets.hovered.weak_bg_fill,
            "{theme:?}: the hovered field fill is {:?}, not the hovered widget fill",
            hovered_field.fill
        );
        assert_ne!(
            hovered_field.fill,
            visuals.text_edit_bg_color(),
            "{theme:?}: hovering painted the text-edit extreme background"
        );
        assert_one_accent_border(
            &hovered,
            "Left-Pane Width",
            hovered_field.rect,
            &format!("{theme:?}: hovered field"),
        );
    }
}

/// Clicking a hovered number field keeps its hovered fill through focus and
/// paints the 1 px accent border instead of the text-edit extreme background,
/// in both themes.
#[test]
fn clicking_a_number_field_preserves_the_hovered_fill_without_turning_black() {
    for theme in [Theme::Dark, Theme::Light] {
        let (mut shell, ctx, settled) = settled_settings_frame_in_theme(theme);
        let visuals = ctx.style_of(theme).visuals.clone();
        let field = number_field_text(&settled, "Left-Pane Width", "35");
        let pos = field.centre;

        let hovered = render_frame_shapes(&mut shell, &ctx, move_to(pos));
        let hovered_fill = number_field_rect_at(&hovered, "Left-Pane Width", pos).fill;
        assert_eq!(
            hovered_fill, visuals.widgets.hovered.weak_bg_fill,
            "{theme:?}: the hovered field fill is {hovered_fill:?}, not the hovered widget fill"
        );

        render_frame_shapes(&mut shell, &ctx, click_at(pos));
        let editing = render_frame_shapes(&mut shell, &ctx, move_to(pos));
        let editing_field = number_field_rect_at(&editing, "Left-Pane Width", pos);
        assert_eq!(
            editing_field.fill, hovered_fill,
            "{theme:?}: clicking the hovered field changed its fill to {:?}",
            editing_field.fill
        );
        assert_ne!(
            editing_field.fill,
            visuals.text_edit_bg_color(),
            "{theme:?}: focusing painted the text-edit extreme background"
        );
        assert_one_accent_border(
            &editing,
            "Left-Pane Width",
            editing_field.rect,
            &format!("{theme:?}: clicked field"),
        );
    }
}

/// Pressing a hovered number field drops to the resting fill and keeps the
/// 1 px accent border instead of the theme's active fill and outline, in both
/// themes.
#[test]
fn pressing_a_number_field_reverts_to_the_resting_fill_with_an_accent_border_in_both_themes() {
    for theme in [Theme::Dark, Theme::Light] {
        let (mut shell, ctx, settled) = settled_settings_frame_in_theme(theme);
        let visuals = ctx.style_of(theme).visuals.clone();
        let field = number_field_text(&settled, "Left-Pane Width", "35");
        let pos = field.centre;

        let hovered = render_frame_shapes(&mut shell, &ctx, move_to(pos));
        let hovered_fill = number_field_rect_at(&hovered, "Left-Pane Width", pos).fill;
        assert_eq!(
            hovered_fill, visuals.widgets.hovered.weak_bg_fill,
            "{theme:?}: the hovered field fill is {hovered_fill:?}, not the hovered widget fill"
        );

        let pressed = render_frame_shapes(&mut shell, &ctx, press_at(pos));
        let pressed_field = number_field_rect_at(&pressed, "Left-Pane Width", pos);
        assert_eq!(
            pressed_field.fill, visuals.widgets.inactive.weak_bg_fill,
            "{theme:?}: pressing the hovered field painted {:?}, not the resting inactive fill",
            pressed_field.fill
        );
        assert_ne!(
            pressed_field.fill, visuals.widgets.active.weak_bg_fill,
            "{theme:?}: pressing painted the theme's active fill"
        );
        let row = find_text(&pressed.texts, "Left-Pane Width");
        let bordered: Vec<&PaintedRect> = rects_in_band(&pressed.rects, row_band(row))
            .into_iter()
            .filter(|rect| rect.stroke_width > 0.0)
            .collect();
        assert_eq!(
            bordered.len(),
            1,
            "{theme:?}: the pressed row paints {} borders, not one: {bordered:?}",
            bordered.len()
        );
        assert_eq!(
            bordered[0].stroke_color, ACCENT,
            "{theme:?}: the pressed field border is {:?}, not the accent",
            bordered[0].stroke_color
        );
        assert_one_accent_border(
            &pressed,
            "Left-Pane Width",
            pressed_field.rect,
            &format!("{theme:?}: pressed field"),
        );
    }
}

/// Tabbing to a number field with the pointer elsewhere keeps its resting
/// fill instead of the text-edit extreme background and paints the 1 px
/// accent focus border, in both themes.
#[test]
fn tabbing_to_a_number_field_preserves_the_resting_fill_without_turning_black() {
    for theme in [Theme::Dark, Theme::Light] {
        let (mut shell, ctx, _) = settled_settings_frame_in_theme(theme);
        let visuals = ctx.style_of(theme).visuals.clone();
        let mut time = 0.0;
        for _ in 0..4 {
            let (_, next) = tab_and_settle(&mut shell, &ctx, time);
            time = next;
        }
        let (tabbed, _) = tab_and_settle(&mut shell, &ctx, time);
        let scale_value = number_field_text(&tabbed, "Interface Scale", "100");
        let tabbed_field = number_field_rect_at(&tabbed, "Interface Scale", scale_value.centre);
        assert_eq!(
            tabbed_field.fill, visuals.widgets.inactive.weak_bg_fill,
            "{theme:?}: Tab focus changed the field fill to {:?}",
            tabbed_field.fill
        );
        assert_ne!(
            tabbed_field.fill,
            visuals.text_edit_bg_color(),
            "{theme:?}: Tab focus painted the text-edit extreme background"
        );
        assert_one_accent_border(
            &tabbed,
            "Interface Scale",
            tabbed_field.rect,
            &format!("{theme:?}: Tab-focused field"),
        );
    }
}

/// A drag over the settings screen's static text selects nothing, so the
/// copy key copies nothing. The Details pane keeps its selection, while the
/// History rows are not selectable; their drag-and-copy tests pin both.
#[test]
fn a_drag_across_settings_text_copies_nothing() {
    let (mut shell, ctx, frame) = settled_settings_frame();

    let logo = header_logo_mesh(&frame).rect;
    let settings = find_text(&frame.texts, "Settings");
    let settings_rect = Rect::from_min_size(
        pos2(settings.left, settings.top),
        vec2(settings.width, galley_height(settings)),
    );

    for (content, rect) in [("Settings", settings_rect), ("Logo", logo)] {
        let press = pos2(rect.left() + 1.0, rect.center().y);
        let drag_to = pos2(rect.right() - 1.0, rect.center().y);
        copied_texts(&mut shell, &ctx, press_at(press));
        copied_texts(&mut shell, &ctx, vec![Event::PointerMoved(drag_to)]);
        copied_texts(&mut shell, &ctx, release_at(drag_to));

        let copied = copied_texts(&mut shell, &ctx, vec![Event::Copy]);
        assert!(
            copied.is_empty(),
            "a drag over {content:?} copied {copied:?}"
        );
        let after = render_frame_shapes(&mut shell, &ctx, Vec::new());
        let settings = find_text(&after.texts, "Settings");
        assert!(
            !settings.selection_highlight,
            "the drag over {content:?} left a selection highlight on the header"
        );
    }

    for content in ["Global Keybind", "MiB"] {
        let text = find_text(&frame.texts, content);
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

// Show and Hide have the same width, the pill formula's output for either:
// pill_width("Show") = pill_width("Hide") = 4 × 6.5 + 14 = 40.
const CHOICE_WIDTH: f32 = 40.0;
// The container spans both choices with no gap between them: 40 + 40.
const SEGMENTED_CONTAINER_WIDTH: f32 = CHOICE_WIDTH * 2.0;
// Fully rounded ends: half the 20 px settings row height.
const PILL_CORNER_RADIUS: CornerRadius = CornerRadius::same(10);

/// The fill corners of a two-choice selector's lit segment: the outer end
/// follows the container's capsule ends while the split edge stays square.
fn lit_fill_corners(lit_left: bool) -> CornerRadius {
    let round = PILL_CORNER_RADIUS.nw;
    if lit_left {
        CornerRadius {
            nw: round,
            sw: round,
            ne: 0,
            se: 0,
        }
    } else {
        CornerRadius {
            nw: 0,
            sw: 0,
            ne: round,
            se: round,
        }
    }
}

/// Asserts `fill` spans `lit_cell` edge to edge — flush against the container
/// outline with no gap — and rounds only its outer end.
fn assert_fill_flush_with_lit_cell(fill: &PaintedRect, lit_cell: Rect, lit_left: bool) {
    assert_eq!(
        fill.rect, lit_cell,
        "the accent fill {:?} is not flush with the lit cell {:?}",
        fill.rect, lit_cell,
    );
    assert_eq!(
        fill.corner_radius,
        lit_fill_corners(lit_left),
        "the accent fill corners do not round only the outer end",
    );
}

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
    settled_settings_frame_with_theme(settings, Theme::Dark)
}

/// A settled settings frame in `theme` under the shipped defaults.
fn settled_settings_frame_in_theme(theme: Theme) -> (UiShell, eframe::egui::Context, PaintedFrame) {
    settled_settings_frame_with_theme(Settings::default(), theme)
}

/// The observable settings-screen state checked around inert interactions.
#[derive(Debug, PartialEq)]
struct SettingsScreenState {
    open: bool,
    settings: Settings,
    form: crate::settings_form::SettingsForm,
    validation: Option<String>,
    capturing: bool,
    persisted: String,
}

fn settings_screen_state(shell: &UiShell, path: &std::path::Path) -> SettingsScreenState {
    SettingsScreenState {
        open: shell.settings_open(),
        settings: shell.settings().clone(),
        form: shell.settings_form.clone(),
        validation: shell
            .settings_form
            .validation_message(NumberField::WindowWidth),
        capturing: shell.capturing_keybind,
        persisted: std::fs::read_to_string(path).unwrap(),
    }
}

/// Hovers `point` and advances past the default tooltip delay.
fn hover_settings_icon_past_delay(
    shell: &mut UiShell,
    ctx: &eframe::egui::Context,
    point: Pos2,
) -> PaintedFrame {
    render_frame_shapes_at_time(shell, ctx, move_to(point), Some(1.0));
    render_frame_shapes_at_time(shell, ctx, Vec::new(), Some(1.6));
    render_frame_shapes_at_time(shell, ctx, Vec::new(), Some(1.61))
}

/// The tooltip shown after hovering `line`'s info icon past the delay.
fn settings_tooltip_for_line(line: &str, theme: Theme) -> PaintedTooltip {
    let (mut shell, ctx) = settled_settings_shell_in_theme(theme);
    let settled = render_frame_shapes_at_time(&mut shell, &ctx, Vec::new(), Some(0.0));
    let glyph = info_glyph(&settled, line);
    let shown = hover_settings_icon_past_delay(&mut shell, &ctx, glyph.centre);
    assert_eq!(
        shown.tooltips.len(),
        1,
        "{line:?}: hovering the info icon painted {} tooltips, not one",
        shown.tooltips.len()
    );
    shown.tooltips.into_iter().next().unwrap()
}

/// The tooltip layers painted after hovering `point` past the default delay,
/// from a freshly settled settings screen.
fn settings_tooltips_after_hover_at(point: Pos2, theme: Theme) -> Vec<PaintedTooltip> {
    let (mut shell, ctx) = settled_settings_shell_in_theme(theme);
    hover_settings_icon_past_delay(&mut shell, &ctx, point).tooltips
}

/// Asserts no painted row rect fills or outlines the icon hit box and no
/// accent hover fill covers it.
fn assert_no_icon_hover_paint(
    frame: &PaintedFrame,
    label: &PaintedText,
    hit_box: Rect,
    theme: Theme,
) {
    let painted: Vec<&PaintedRect> = row_local_rects(&frame.rects, row_band(label))
        .into_iter()
        .filter(|rect| {
            rect.rect.intersects(hit_box)
                && (rect.fill != Color32::TRANSPARENT || rect.stroke_width > 0.0)
        })
        .collect();
    assert!(
        painted.is_empty(),
        "{theme:?}: hovering the icon painted row rects over its hit box: {painted:?}"
    );
    let accent: Vec<&PaintedRect> = rects_in_band(&frame.rects, row_band(label))
        .into_iter()
        .filter(|rect| {
            rect.rect.intersects(hit_box)
                && (rect.fill == ACCENT
                    || rect.stroke_color == ACCENT
                    || rect.fill.to_srgba_unmultiplied() == accent_fill().to_srgba_unmultiplied())
        })
        .collect();
    assert!(
        accent.is_empty(),
        "{theme:?}: hovering the icon painted accent feedback over its hit box: {accent:?}"
    );
}

/// The info glyph painted on `line`'s settings row.
fn info_glyph<'a>(frame: &'a PaintedFrame, line: &str) -> &'a PaintedText {
    let label = find_text(&frame.texts, line);
    texts_in_band(&frame.texts, row_band(label))
        .into_iter()
        .find(|text| text.text == INFO_GLYPH)
        .unwrap_or_else(|| panic!("{line:?} paints no info glyph"))
}

/// A store-backed shell past its launch frame with `settings` loaded and its
/// file replaced by `sentinel`, so writes are visible as content changes.
fn store_backed_shell_with_sentinel(
    settings: Settings,
    sentinel: &str,
) -> (
    tempfile::TempDir,
    std::path::PathBuf,
    rappel_core::SettingsStore,
    UiShell,
) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("settings.toml");
    let store = rappel_core::SettingsStore::at(path.clone());
    store.save(&settings).unwrap();
    let mut shell = UiShell::new(SettingsKeeper::load(Some(store.clone())));
    settle_launch(&mut shell);
    std::fs::write(&path, sentinel).unwrap();
    (dir, path, store, shell)
}

/// An open settings screen with a saved store and an invalid Window Width
/// draft, settled past the grid's sizing pass. The tempdir keeps the store
/// path alive alongside the screen state.
fn settings_screen_with_invalid_window_width() -> (
    tempfile::TempDir,
    std::path::PathBuf,
    UiShell,
    eframe::egui::Context,
    PaintedFrame,
) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("settings.toml");
    let store = rappel_core::SettingsStore::at(path.clone());
    store.save(&Settings::default()).unwrap();

    let mut shell = UiShell::new(SettingsKeeper::load(Some(store)));
    settle_launch(&mut shell);
    shell.open_settings();
    let ctx = frame_context();
    render_frame_shapes(&mut shell, &ctx, Vec::new());
    render_frame_shapes(&mut shell, &ctx, Vec::new());
    shell.settings_form.set_draft(NumberField::WindowWidth, 1);
    let frame = render_frame_shapes(&mut shell, &ctx, Vec::new());
    assert!(
        shell
            .settings_form
            .validation_message(NumberField::WindowWidth)
            .is_some(),
        "the invalid Window Width draft paints no validation message"
    );
    (dir, path, shell, ctx, frame)
}

/// Presses Tab for one frame and then renders a settling frame, returning the
/// settled frame and the next explicit clock instant.
fn tab_and_settle(
    shell: &mut UiShell,
    ctx: &eframe::egui::Context,
    time: f64,
) -> (PaintedFrame, f64) {
    render_frame_shapes_at_time(shell, ctx, key_event(eframe::egui::Key::Tab), Some(time));
    let settled = render_frame_shapes_at_time(shell, ctx, Vec::new(), Some(time + 0.01));
    (settled, time + 0.02)
}

/// An info icon's 16 px padded hit box.
fn icon_hit_box(frame: &PaintedFrame, line: &str) -> Rect {
    let glyph = info_glyph(frame, line);
    Rect::from_center_size(glyph.centre, vec2(16.0, 16.0))
}

/// Painted row-local rects that fill or stroke `line`'s info icon hit box.
fn icon_painted_rects<'a>(frame: &'a PaintedFrame, line: &str) -> Vec<&'a PaintedRect> {
    let hit_box = icon_hit_box(frame, line);
    let label = find_text(&frame.texts, line);
    row_local_rects(&frame.rects, row_band(label))
        .into_iter()
        .filter(|rect| {
            rect.rect.intersects(hit_box)
                && (rect.fill != Color32::TRANSPARENT || rect.stroke_width > 0.0)
        })
        .collect()
}

/// The info icon label lines whose glyph is painted in the accent on focus.
fn focused_info_lines(frame: &PaintedFrame) -> Vec<&'static str> {
    INFO_LABEL_LINES
        .iter()
        .copied()
        .filter(|line| info_glyph(frame, line).colour == ACCENT)
        .collect()
}

/// The accent-stroked rects painted in `line`'s settings row band.
fn accent_stroked_rects_in_row<'a>(frame: &'a PaintedFrame, line: &str) -> Vec<&'a PaintedRect> {
    let label = find_text(&frame.texts, line);
    rects_in_band(&frame.rects, row_band(label))
        .into_iter()
        .filter(|rect| rect.stroke_width > 0.0 && rect.stroke_color == ACCENT)
        .collect()
}

/// Asserts `line`'s row paints exactly one 1 px accent border matching `rect`.
fn assert_one_accent_border(frame: &PaintedFrame, line: &str, rect: Rect, context: &str) {
    let borders = accent_stroked_rects_in_row(frame, line);
    assert_eq!(
        borders.len(),
        1,
        "{context}: the row paints {} accent borders, not one: {borders:?}",
        borders.len()
    );
    let border = borders[0];
    assert_eq!(
        border.stroke_width, 1.0,
        "{context}: the accent border is {} px, not 1 px",
        border.stroke_width
    );
    assert_eq!(
        border.rect, rect,
        "{context}: the accent border {:?} does not match the field rect {rect:?}",
        border.rect
    );
}

/// Asserts `line`'s row paints the focus styling of its associated control.
fn assert_row_control_focused(
    frame: &PaintedFrame,
    ctx: &eframe::egui::Context,
    line: &str,
    control: RowControl,
) {
    let outlined = accent_stroked_rects_in_row(frame, line);
    match control {
        RowControl::Keybind | RowControl::Number => {
            assert_eq!(
                outlined.len(),
                1,
                "{line:?}: the focused row paints {} accent outlines, not one: {outlined:?}",
                outlined.len()
            );
            let outline = outlined[0];
            assert_eq!(
                outline.stroke_width, 1.0,
                "{line:?}: the focused control outline is {} px, not 1 px",
                outline.stroke_width
            );
            assert_eq!(
                outline.stroke_color, ACCENT,
                "{line:?}: the focused control outline is {:?}, not the accent",
                outline.stroke_color
            );
            assert!(
                outline.rect.width() > 50.0,
                "{line:?}: the focused control outline {:?} is not the wide control field",
                outline.rect
            );
        }
        RowControl::Segmented => {
            let thick: Vec<&PaintedRect> = outlined
                .into_iter()
                .filter(|rect| rect.stroke_width > 1.0)
                .collect();
            assert!(
                thick.is_empty(),
                "{line:?}: the focused segmented selector still paints an accent focus outline: {thick:?}"
            );
            let focused_id = ctx
                .memory(|memory| memory.focused())
                .unwrap_or_else(|| panic!("{line:?}: no control has keyboard focus"));
            let focused_rect = ctx
                .read_response(focused_id)
                .map(|response| response.rect)
                .unwrap_or_else(|| panic!("{line:?}: the focused control has no painted rect"));
            let container = settings_container(frame, line);
            assert!(
                container.rect.contains(focused_rect.center()),
                "{line:?}: the focused control rect {focused_rect:?} is not inside its segmented container {:?}",
                container.rect
            );
            let label = find_text(&frame.texts, line);
            let focused_lit = rects_in_band(&frame.rects, row_band(label))
                .into_iter()
                .any(|rect| rect.fill == ACCENT && rect.rect.contains(focused_rect.center()));
            let fills = accent_fill_rects(frame, line);
            if focused_lit {
                assert!(
                    fills.is_empty(),
                    "{line:?}: focusing the lit segment paints a translucent hover fill: {fills:?}"
                );
            } else {
                assert_eq!(
                    fills.len(),
                    1,
                    "{line:?}: focusing an unlit segment paints {} translucent accent fills, not one",
                    fills.len()
                );
                assert!(
                    fills[0].rect.contains(focused_rect.center()),
                    "{line:?}: the hover fill at {:?} is not over the focused segment {focused_rect:?}",
                    fills[0].rect
                );
            }
        }
    }
}

/// The painted texts carried by one tooltip layer.
fn tooltip_texts(tooltip: &PaintedTooltip) -> Vec<&str> {
    tooltip
        .texts
        .iter()
        .map(|text| text.text.as_str())
        .collect()
}

/// A settings shell and context settled past the grid's sizing pass at an
/// explicit clock instant, for delayed hover tests.
fn settled_settings_shell_in_theme(theme: Theme) -> (UiShell, eframe::egui::Context) {
    let mut shell = UiShell::new(SettingsKeeper::new(Settings::default(), None));
    settle_launch(&mut shell);
    shell.open_settings();
    let ctx = frame_context();
    ctx.set_theme(theme);
    render_frame_shapes_at_time(&mut shell, &ctx, Vec::new(), Some(0.0));
    render_frame_shapes_at_time(&mut shell, &ctx, Vec::new(), Some(0.0));
    (shell, ctx)
}

fn settled_settings_frame_with_theme(
    settings: Settings,
    theme: Theme,
) -> (UiShell, eframe::egui::Context, PaintedFrame) {
    let mut shell = UiShell::new(SettingsKeeper::new(settings, None));
    settle_launch(&mut shell);
    shell.open_settings();
    let ctx = frame_context();
    ctx.set_theme(theme);
    // The grid's first frame is a sizing pass; the second is the settled one.
    render_frame(&mut shell, &ctx, Vec::new());
    let frame = render_frame_shapes(&mut shell, &ctx, Vec::new());
    (shell, ctx, frame)
}

/// The number field's painted value text named `value`, read from
/// `row_label`'s row band.
fn number_field_text<'a>(frame: &'a PaintedFrame, row_label: &str, value: &str) -> &'a PaintedText {
    let row = find_text(&frame.texts, row_label);
    texts_in_band(&frame.texts, row_band(row))
        .into_iter()
        .find(|text| text.text == value)
        .unwrap_or_else(|| panic!("the {row_label:?} row paints no number field value {value:?}"))
}

/// The number field's filled frame rect in `row_label`'s row band, containing
/// `pos`; transparent stroke overlays are not the field frame.
fn number_field_rect_at<'a>(
    frame: &'a PaintedFrame,
    row_label: &str,
    pos: Pos2,
) -> &'a PaintedRect {
    let row = find_text(&frame.texts, row_label);
    let rects: Vec<&PaintedRect> = rects_in_band(&frame.rects, row_band(row))
        .into_iter()
        .filter(|rect| rect.rect.contains(pos) && rect.fill != Color32::TRANSPARENT)
        .collect();
    assert_eq!(
        rects.len(),
        1,
        "the {row_label:?} row paints {} number field rects containing {pos:?}, not one",
        rects.len()
    );
    rects[0]
}

/// Asserts the focused field's selected digits use the active theme's selection
/// stroke over its selection fill, never the accent or hardcoded white.
fn assert_selected_digits_use_theme_selection(
    frame: &PaintedFrame,
    theme: Theme,
    visuals: &Visuals,
) {
    let selected = number_field_text(frame, "Left-Pane Width", "35");
    assert!(
        selected.selection_highlight,
        "{theme:?}: the selected number field paints no selection highlight"
    );
    assert!(
        !selected.glyph_colours.is_empty(),
        "{theme:?}: the selected number field paints no glyph vertices"
    );
    for colour in &selected.glyph_colours {
        assert_eq!(
            *colour, visuals.selection.stroke.color,
            "{theme:?}: a selected glyph is painted {colour:?}, not the theme selection stroke {:?}",
            visuals.selection.stroke.color
        );
        assert_ne!(
            *colour, ACCENT,
            "{theme:?}: selected digits are painted in the accent colour"
        );
        assert_ne!(
            *colour,
            Color32::WHITE,
            "{theme:?}: selected digits are painted in hardcoded white"
        );
    }
    assert!(
        !selected.background_colours.is_empty(),
        "{theme:?}: the selected number field paints no selection background vertices"
    );
    for colour in &selected.background_colours {
        assert_eq!(
            *colour, visuals.selection.bg_fill,
            "{theme:?}: the selection highlight is painted {colour:?}, not the theme selection fill {:?}",
            visuals.selection.bg_fill
        );
        assert_ne!(
            *colour, ACCENT,
            "{theme:?}: the selection highlight is painted in the accent colour"
        );
        assert_ne!(
            *colour,
            Color32::WHITE,
            "{theme:?}: the selection highlight is painted in hardcoded white"
        );
    }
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

/// Every on/off toggle offers the actions Show and Hide: each row paints both labels once.
#[test]
fn every_on_off_row_paints_show_and_hide() {
    let (_, _, frame) = settled_settings_frame();

    for row_label in [
        "Left-Pane Metadata",
        "Right-Pane Visibility",
        "Right-Pane Line Numbers",
        "Right-Pane Format Inventory",
        "White-Space Hints",
    ] {
        let row = find_text(&frame.texts, row_label);
        let row_texts = texts_in_band(&frame.texts, row_band(row));
        for choice in ["Show", "Hide"] {
            let painted = row_texts.iter().filter(|text| text.text == choice).count();
            assert_eq!(
                painted, 1,
                "the {row_label:?} row paints {painted} {choice:?} labels, not one"
            );
        }
    }
}

/// The white-space hints row paints one rounded container across both
/// choices: a single 1 px accent outline with fully rounded ends, exactly as
/// wide as the two choices' widths added together, spanning both choice
/// texts — no separate pills and no gap between the choices.
#[test]
fn the_white_space_hints_row_paints_one_rounded_container_across_both_choices() {
    let (_, _, frame) = settled_settings_frame();

    let container = settings_container(&frame, "White-Space Hints");
    let label = find_text(&frame.texts, "White-Space Hints");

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
    for choice in ["Show", "Hide"] {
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

/// With the default white-space setting, the active Show choice's segment is
/// filled edge to edge in the accent, flush with the container outline and
/// painted in white, while the other choice shows accent text on a transparent
/// fill: no accent fill — translucent or otherwise — covers the Hide cell.
#[test]
fn the_white_space_hints_row_fills_the_active_choice_and_leaves_the_other_plain() {
    let (shell, _, frame) = settled_settings_frame();

    assert!(
        shell.settings().white_space_hints,
        "the shipped white-space hints setting is not true"
    );

    let container = settings_container(&frame, "White-Space Hints");
    let label = find_text(&frame.texts, "White-Space Hints");

    // The active choice: white text on an accent fill flush with the
    // container's outline, over the Show cell.
    let show = choice_text(&frame, "White-Space Hints", "Show");
    assert_eq!(
        show.colour,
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
    assert_fill_flush_with_lit_cell(
        fill,
        Rect::from_x_y_ranges(
            container.rect.left()..=(container.rect.left() + CHOICE_WIDTH),
            container.rect.top()..=container.rect.bottom(),
        ),
        true,
    );
    assert!(
        fill.rect.center().x < container.rect.left() + CHOICE_WIDTH,
        "the accent fill at {:?} is not over the Show cell",
        fill.rect,
    );

    // The other choice: accent text, and no filled rect over its cell.
    let hide = choice_text(&frame, "White-Space Hints", "Hide");
    assert_eq!(hide.colour, ACCENT, "the other choice is not in the accent");
    let hide_cell = Rect::from_x_y_ranges(
        (container.rect.left() + CHOICE_WIDTH)..=container.rect.right(),
        container.rect.top()..=container.rect.bottom(),
    );
    let band = row_band(label);
    let filled_over_hide: Vec<&PaintedRect> = row_local_rects(&frame.rects, band)
        .into_iter()
        .filter(|rect| {
            rect.fill != Color32::TRANSPARENT && rect.rect.intersect(hide_cell).area() > 0.0
        })
        .collect();
    assert!(
        filled_over_hide.is_empty(),
        "filled rects {:?} cover the Hide cell",
        filled_over_hide,
    );
}

/// Clicking a segment still chooses it: after a click on the Hide
/// segment, the next frame paints the accent fill over the Hide cell with
/// white text on "Hide" and accent text on the now-plain "Show",
/// inside the same container, and the stored setting keeps the choice.
#[test]
fn a_click_on_the_white_space_hints_row_moves_the_accent_fill_to_the_clicked_choice() {
    // One context for the whole workflow: egui hit-tests a frame's clicks
    // against the widgets the previous frame painted.
    let (mut shell, ctx, frame) = settled_settings_frame();
    let container = settings_container(&frame, "White-Space Hints");

    // The Hide segment's centre: the cell right of the Show choice's.
    let hide_centre = pos2(
        container.rect.right() - CHOICE_WIDTH / 2.0,
        container.rect.center().y,
    );
    render_frame_shapes(&mut shell, &ctx, click_at(hide_centre));
    // The frame after the click, painted from the chosen setting.
    let frame = render_frame_shapes(&mut shell, &ctx, Vec::new());

    assert!(
        !shell.settings().white_space_hints,
        "a click on Hide did not store false"
    );

    let container = settings_container(&frame, "White-Space Hints");
    let label = find_text(&frame.texts, "White-Space Hints");
    let show = choice_text(&frame, "White-Space Hints", "Show");
    let hide = choice_text(&frame, "White-Space Hints", "Hide");
    assert_eq!(
        hide.colour,
        Color32::WHITE,
        "the chosen choice is not painted in white"
    );
    assert_eq!(
        show.colour, ACCENT,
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
        fills[0].rect.center().x > container.rect.left() + CHOICE_WIDTH
            && fills[0].rect.center().x < container.rect.right(),
        "the accent fill at {:?} is not over the Hide cell",
        fills[0].rect,
    );

    // A click back on Show restores the shipped setting and its chip.
    let show_centre = pos2(
        container.rect.left() + CHOICE_WIDTH / 2.0,
        container.rect.center().y,
    );
    render_frame_shapes(&mut shell, &ctx, click_at(show_centre));
    let frame = render_frame_shapes(&mut shell, &ctx, Vec::new());
    assert!(
        shell.settings().white_space_hints,
        "a click on Show did not restore true"
    );
    assert_eq!(
        choice_text(&frame, "White-Space Hints", "Show").colour,
        Color32::WHITE,
        "the re-chosen Show choice is not painted in white"
    );
}

/// Hovering the unselected choice fills its whole segment cell with the
/// accent family's translucent alpha — the same hover feedback the pills
/// gave — rounding only its outer end like the selected choice, while the
/// selected choice keeps its solid chip. Moving the pointer away clears the
/// fill again.
#[test]
fn hovering_a_white_space_choice_fills_its_segment_and_leaving_clears_the_fill() {
    // One context for the whole workflow: egui hit-tests a frame's pointer
    // moves against the widgets the previous frame painted. The settled
    // frame's cell geometry is what the assertions read.
    let (mut shell, ctx, settled) = settled_settings_frame();
    let container = settings_container(&settled, "White-Space Hints");

    // The Hide segment's cell: right of the Show choice's width.
    let hide_centre = pos2(
        container.rect.right() - CHOICE_WIDTH / 2.0,
        container.rect.center().y,
    );
    let hide_cell = Rect::from_x_y_ranges(
        (container.rect.left() + CHOICE_WIDTH)..=container.rect.right(),
        container.rect.top()..=container.rect.bottom(),
    );

    // Hover the unselected Hide segment: its cell fills with the
    // translucent accent, and no translucent fill reaches over the Show
    // cell (whose solid chip is a different colour).
    let frame = render_frame_shapes(&mut shell, &ctx, move_to(hide_centre));
    let fills = accent_fill_rects(&frame, "White-Space Hints");
    assert_eq!(
        fills.len(),
        1,
        "hovering paints {} translucent accent fills, not one",
        fills.len()
    );
    assert_eq!(
        fills[0].rect, hide_cell,
        "the hover fill at {:?} does not fill the whole Hide cell",
        fills[0].rect,
    );
    assert_eq!(
        fills[0].corner_radius,
        lit_fill_corners(false),
        "the hover fill corners do not round only the outer end",
    );

    // Move the pointer away from the row: the hover fill clears, leaving no
    // translucent accent fill over either cell.
    let away = pos2(container.rect.center().x, container.rect.top() - 20.0);
    let frame = render_frame_shapes(&mut shell, &ctx, move_to(away));
    let fills = accent_fill_rects(&frame, "White-Space Hints");
    assert!(
        fills.is_empty(),
        "the hover fill {:?} survives the pointer leaving the row",
        fills,
    );

    // Select Hide, then hover the now-unselected Show segment on the left:
    // its hover fill rounds only its left, outer end.
    render_frame_shapes(&mut shell, &ctx, click_at(hide_centre));
    assert!(
        !shell.settings().white_space_hints,
        "a click on Hide did not clear white_space_hints"
    );
    let show_centre = pos2(
        container.rect.left() + CHOICE_WIDTH / 2.0,
        container.rect.center().y,
    );
    let frame = render_frame_shapes(&mut shell, &ctx, move_to(show_centre));
    let fills = accent_fill_rects(&frame, "White-Space Hints");
    assert_eq!(
        fills.len(),
        1,
        "hovering Show paints {} translucent accent fills, not one",
        fills.len()
    );
    let show_cell = Rect::from_x_y_ranges(
        container.rect.left()..=container.rect.left() + CHOICE_WIDTH,
        container.rect.top()..=container.rect.bottom(),
    );
    assert_eq!(
        fills[0].rect, show_cell,
        "the hover fill at {:?} does not fill the whole Show cell",
        fills[0].rect,
    );
    assert_eq!(
        fills[0].corner_radius,
        lit_fill_corners(true),
        "the left hover fill corners do not round only the outer end",
    );
}

/// Focusing an unselected choice paints the same translucent accent fill as
/// hovering it, with no focus outline, while the container keeps its thin
/// 1 px outline. Focusing the already-lit choice leaves its solid fill and
/// white text unchanged, matching hover on a lit segment.
///
/// egui does not focus a clicked `interact` widget, and keyboard automation
/// remains a known gap, so the test grants a segment the focus Tab would leave
/// behind and pins only the painted contract.
#[test]
fn a_focused_choice_matches_hover_styling_without_a_focus_outline() {
    let (mut shell, ctx, settled) = settled_settings_frame();
    let container = settings_container(&settled, "White-Space Hints");
    let (show_cell, hide_cell) = choice_cells(container);

    // Give the unselected Hide segment keyboard focus — the state Tab leaves
    // behind.
    let hide_id = Id::unique("rappel_settings_white_space_hints").with("Hide");
    ctx.memory_mut(|m| m.request_focus(hide_id));
    let frame = render_frame_shapes(&mut shell, &ctx, Vec::new());

    let label = find_text(&frame.texts, "White-Space Hints");
    let row_rects = rects_in_band(&frame.rects, row_band(label));
    let thick: Vec<&PaintedRect> = row_rects
        .into_iter()
        .filter(|rect| rect.stroke_width > 1.0 && rect.stroke_color == ACCENT)
        .collect();
    assert!(
        thick.is_empty(),
        "the focused row paints an accent focus outline: {thick:?}"
    );

    let fills = accent_fill_rects(&frame, "White-Space Hints");
    assert_eq!(
        fills.len(),
        1,
        "focusing the unselected Hide segment paints {} translucent accent fills, not one",
        fills.len()
    );
    assert_eq!(
        fills[0].rect, hide_cell,
        "the focus fill at {:?} does not fill the whole Hide cell",
        fills[0].rect,
    );
    assert_eq!(
        fills[0].corner_radius,
        lit_fill_corners(false),
        "the focus fill corners do not round only the outer end",
    );
    let container_after = settings_container(&frame, "White-Space Hints");
    assert_eq!(
        container_after.rect, container.rect,
        "the container's outline moved when a segment was focused"
    );

    // Focusing the lit Show segment paints no extra fill or outline on top of
    // its solid accent fill and white text.
    let show_id = Id::unique("rappel_settings_white_space_hints").with("Show");
    ctx.memory_mut(|m| m.request_focus(show_id));
    let lit_frame = render_frame_shapes(&mut shell, &ctx, Vec::new());
    let lit_text = choice_text(&lit_frame, "White-Space Hints", "Show");
    assert_eq!(
        lit_text.colour,
        Color32::WHITE,
        "the focused lit Show choice lost its white text"
    );
    assert!(
        accent_fill_rects(&lit_frame, "White-Space Hints").is_empty(),
        "focusing the lit Show choice added a translucent hover fill"
    );
    let lit_row_rects = rects_in_band(
        &lit_frame.rects,
        row_band(find_text(&lit_frame.texts, "White-Space Hints")),
    );
    let lit_outline: Vec<&PaintedRect> = lit_row_rects
        .into_iter()
        .filter(|rect| rect.stroke_width > 1.0 && rect.stroke_color == ACCENT)
        .collect();
    assert!(
        lit_outline.is_empty(),
        "focusing the lit Show choice paints an accent focus outline: {lit_outline:?}"
    );
    let lit_fill = rects_in_band(
        &lit_frame.rects,
        row_band(find_text(&lit_frame.texts, "White-Space Hints")),
    )
    .into_iter()
    .find(|rect| rect.fill == ACCENT)
    .expect("the lit Show choice paints no solid accent fill");
    assert!(
        show_cell.contains(lit_fill.rect.center()),
        "the solid accent fill at {:?} is not over the Show cell",
        lit_fill.rect
    );

    // Select Hide, then focus the now-unselected Show segment on the left:
    // its focus fill rounds only its left, outer end.
    render_frame_shapes(&mut shell, &ctx, click_at(hide_cell.center()));
    ctx.memory_mut(|m| m.request_focus(show_id));
    let left_focus_frame = render_frame_shapes(&mut shell, &ctx, Vec::new());
    let left_fills = accent_fill_rects(&left_focus_frame, "White-Space Hints");
    assert_eq!(
        left_fills.len(),
        1,
        "focusing the unselected Show segment paints {} translucent accent fills, not one",
        left_fills.len()
    );
    assert_eq!(
        left_fills[0].rect, show_cell,
        "the focus fill at {:?} does not fill the whole Show cell",
        left_fills[0].rect,
    );
    assert_eq!(
        left_fills[0].corner_radius,
        lit_fill_corners(true),
        "the left focus fill corners do not round only the outer end",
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
    for choice in ["Show", "Hide"] {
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

/// The right pane's visibility is derived, and the default derives Show:
/// the active choice's segment is filled edge to edge in the accent, flush
/// with the container outline and painted in white, while the other choice
/// shows accent text on a transparent fill: no accent fill — translucent or
/// otherwise — covers the Hide cell.
#[test]
fn the_right_pane_visibility_row_fills_the_active_choice_and_leaves_the_other_plain() {
    let (_, _, frame) = settled_settings_frame();

    let container = settings_container(&frame, "Right-Pane Visibility");
    let label = find_text(&frame.texts, "Right-Pane Visibility");

    // The active choice: white text on an accent fill flush with the
    // container's outline, over the Show cell.
    let show = choice_text(&frame, "Right-Pane Visibility", "Show");
    assert_eq!(
        show.colour,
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
    assert_fill_flush_with_lit_cell(
        fill,
        Rect::from_x_y_ranges(
            container.rect.left()..=(container.rect.left() + CHOICE_WIDTH),
            container.rect.top()..=container.rect.bottom(),
        ),
        true,
    );
    assert!(
        fill.rect.center().x < container.rect.left() + CHOICE_WIDTH,
        "the accent fill at {:?} is not over the Show cell",
        fill.rect,
    );

    // The other choice: accent text, and no filled rect over its cell.
    let hide = choice_text(&frame, "Right-Pane Visibility", "Hide");
    assert_eq!(hide.colour, ACCENT, "the other choice is not in the accent");
    let hide_cell = Rect::from_x_y_ranges(
        (container.rect.left() + CHOICE_WIDTH)..=container.rect.right(),
        container.rect.top()..=container.rect.bottom(),
    );
    let filled_over_hide: Vec<&PaintedRect> = row_local_rects(&frame.rects, row_band(label))
        .into_iter()
        .filter(|rect| {
            rect.fill != Color32::TRANSPARENT && rect.rect.intersect(hide_cell).area() > 0.0
        })
        .collect();
    assert!(
        filled_over_hide.is_empty(),
        "filled rects {:?} cover the Hide cell",
        filled_over_hide,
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
    for choice in ["Show", "Hide"] {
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

/// The default setting shows line numbers, so Show is active: its segment
/// is filled edge to edge in the accent, flush with the container outline and
/// painted in white, while the other choice shows accent text on a
/// transparent fill: no accent fill — translucent or otherwise — covers the
/// Hide cell.
#[test]
fn the_right_pane_line_numbers_row_fills_the_active_choice_and_leaves_the_other_plain() {
    let (_, _, frame) = settled_settings_frame();

    let container = settings_container(&frame, "Right-Pane Line Numbers");
    let label = find_text(&frame.texts, "Right-Pane Line Numbers");

    // The active choice: white text on an accent fill flush with the
    // container's outline, over the Show cell.
    let show = choice_text(&frame, "Right-Pane Line Numbers", "Show");
    assert_eq!(
        show.colour,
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
    assert_fill_flush_with_lit_cell(
        fill,
        Rect::from_x_y_ranges(
            container.rect.left()..=(container.rect.left() + CHOICE_WIDTH),
            container.rect.top()..=container.rect.bottom(),
        ),
        true,
    );
    assert!(
        fill.rect.center().x < container.rect.left() + CHOICE_WIDTH,
        "the accent fill at {:?} is not over the Show cell",
        fill.rect,
    );

    // The other choice: accent text, and no filled rect over its cell.
    let hide = choice_text(&frame, "Right-Pane Line Numbers", "Hide");
    assert_eq!(hide.colour, ACCENT, "the other choice is not in the accent");
    let hide_cell = Rect::from_x_y_ranges(
        (container.rect.left() + CHOICE_WIDTH)..=container.rect.right(),
        container.rect.top()..=container.rect.bottom(),
    );
    let filled_over_hide: Vec<&PaintedRect> = row_local_rects(&frame.rects, row_band(label))
        .into_iter()
        .filter(|rect| {
            rect.fill != Color32::TRANSPARENT && rect.rect.intersect(hide_cell).area() > 0.0
        })
        .collect();
    assert!(
        filled_over_hide.is_empty(),
        "filled rects {:?} cover the Hide cell",
        filled_over_hide,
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
/// edge to edge in the accent, flush with the container outline and painted in
/// white, while the other choice shows accent text on a transparent fill: no
/// accent fill — translucent or otherwise — covers the Substring cell.
#[test]
fn the_filter_mode_row_fills_the_active_choice_and_leaves_the_other_plain() {
    let (_, _, frame) = settled_settings_frame();

    let container = settings_container(&frame, "Filtering");
    let label = find_text(&frame.texts, "Filtering");

    // The active choice: white text on an accent fill flush with the
    // container's outline, over the Fuzzy cell.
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
    assert_fill_flush_with_lit_cell(
        fill,
        Rect::from_x_y_ranges(
            container.rect.left()..=(container.rect.left() + FUZZY_CHOICE_WIDTH),
            container.rect.top()..=container.rect.bottom(),
        ),
        true,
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
        .filter(|rect| {
            rect.fill != Color32::TRANSPARENT && rect.rect.intersect(substring_cell).area() > 0.0
        })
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

/// The default setting clears the field on every selection, so the active
/// choice's segment is filled edge to edge in the accent, flush with the
/// container outline and painted in white, while the other choice shows accent
/// text on a transparent fill: no accent fill — translucent or otherwise —
/// covers the On Selection cell.
#[test]
fn the_clear_filter_field_row_fills_the_active_choice_and_leaves_the_other_plain() {
    let (_, _, frame) = settled_settings_frame();

    let container = settings_container(&frame, "Clear Filter Field");
    let label = find_text(&frame.texts, "Clear Filter Field");

    // The active choice: white text on an accent fill flush with the
    // container's outline, over the Always cell.
    let always = choice_text(&frame, "Clear Filter Field", "Always");
    assert_eq!(
        always.colour,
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
    assert_fill_flush_with_lit_cell(
        fill,
        Rect::from_x_y_ranges(
            container.rect.left()..=(container.rect.left() + ALWAYS_CHOICE_WIDTH),
            container.rect.top()..=container.rect.bottom(),
        ),
        true,
    );
    assert!(
        fill.rect.center().x > container.rect.left()
            && fill.rect.center().x < container.rect.left() + ALWAYS_CHOICE_WIDTH,
        "the accent fill at {:?} is not over the Always cell",
        fill.rect,
    );

    // The other choice: accent text, and no filled rect over its cell.
    let on_selection = choice_text(&frame, "Clear Filter Field", "On Selection");
    assert_eq!(
        on_selection.colour, ACCENT,
        "the other choice is not in the accent"
    );
    let on_selection_cell = Rect::from_x_y_ranges(
        (container.rect.left() + ALWAYS_CHOICE_WIDTH)
            ..=(container.rect.left() + ALWAYS_CHOICE_WIDTH + ON_SELECTION_CHOICE_WIDTH),
        container.rect.top()..=container.rect.bottom(),
    );
    let filled_over_on_selection: Vec<&PaintedRect> = rects_in_band(&frame.rects, row_band(label))
        .into_iter()
        .filter(|rect| {
            rect.fill != Color32::TRANSPARENT && rect.rect.intersect(on_selection_cell).area() > 0.0
        })
        .collect();
    assert!(
        filled_over_on_selection.is_empty(),
        "filled rects {:?} cover the On Selection cell",
        filled_over_on_selection,
    );
}

/// The two choice cells, left to right: the Show choice then the Hide one,
/// sharing the container's height.
fn choice_cells(container: &PaintedRect) -> (Rect, Rect) {
    (
        Rect::from_x_y_ranges(
            container.rect.left()..=(container.rect.left() + CHOICE_WIDTH),
            container.rect.top()..=container.rect.bottom(),
        ),
        Rect::from_x_y_ranges(
            (container.rect.left() + CHOICE_WIDTH)..=container.rect.right(),
            container.rect.top()..=container.rect.bottom(),
        ),
    )
}

/// Asserts the metadata row lights Show when the setting is on, and only that
/// choice: one accent fill, flush with the container outline, over that
/// choice's cell with white text on it, while the other choice keeps accent
/// text and no fill.
fn assert_metadata_answer(frame: &PaintedFrame, shown: bool) {
    let container = settings_container(frame, "Left-Pane Metadata");
    let label = find_text(&frame.texts, "Left-Pane Metadata");
    let (show_cell, hide_cell) = choice_cells(container);
    let (choice, other, lit_cell, plain_cell) = if shown {
        ("Show", "Hide", show_cell, hide_cell)
    } else {
        ("Hide", "Show", hide_cell, show_cell)
    };

    assert_eq!(
        choice_text(frame, "Left-Pane Metadata", choice).colour,
        Color32::WHITE,
        "the lit {choice:?} choice is not painted in white"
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
    assert_fill_flush_with_lit_cell(fill, lit_cell, shown);
    assert!(
        lit_cell.contains(fill.rect.center()),
        "the accent fill at {:?} is not over the {choice:?} cell",
        fill.rect,
    );

    assert_eq!(
        choice_text(frame, "Left-Pane Metadata", other).colour,
        ACCENT,
        "the unlit {other:?} choice is not in the accent"
    );
    let covered: Vec<&PaintedRect> = rects_in_band(&frame.rects, row_band(label))
        .into_iter()
        .filter(|rect| {
            rect.fill != Color32::TRANSPARENT && rect.rect.intersect(plain_cell).area() > 0.0
        })
        .collect();
    assert!(
        covered.is_empty(),
        "filled rects {:?} cover the {other:?} cell",
        covered,
    );
}

/// The entry metadata row paints one rounded container across both choices: a
/// single 1 px accent outline with fully rounded ends, exactly as wide as the
/// two choices' widths added together, spanning both choice texts — no
/// separate pills and no gap between the choices.
#[test]
fn the_entry_metadata_row_paints_one_rounded_container_across_both_choices() {
    let (_, _, frame) = settled_settings_frame();

    let container = settings_container(&frame, "Left-Pane Metadata");
    let label = find_text(&frame.texts, "Left-Pane Metadata");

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
    for choice in ["Show", "Hide"] {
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

/// The shipped default is Hide: only the Hide segment lights, and the
/// stored setting is false.
#[test]
fn the_entry_metadata_row_lights_hide_by_default() {
    let (shell, _, frame) = settled_settings_frame();

    assert_metadata_answer(&frame, false);
    assert!(
        !shell.settings().left_pane_metadata,
        "the shipped default is not Hide"
    );
}

/// With the setting on, only the Show segment lights: the Hide
/// choice stays accent text on the container's transparent fill.
#[test]
fn the_entry_metadata_row_lights_show_on_its_own() {
    let (shell, _, frame) = settled_settings_frame_with(Settings {
        left_pane_metadata: true,
        ..Settings::default()
    });

    assert_metadata_answer(&frame, true);
    assert!(
        shell.settings().left_pane_metadata,
        "the stored true setting was not read back"
    );
}

/// The two segments pick Show and Hide and nothing else: a click on
/// Show from the default stores true and lights Show on the next frame,
/// then a click on Hide stores false and lights Hide again.
#[test]
fn clicks_on_the_entry_metadata_row_pick_show_and_hide() {
    // One context for the whole workflow: egui hit-tests a frame's clicks
    // against the widgets the previous frame painted.
    let (mut shell, ctx, frame) = settled_settings_frame();
    let container = settings_container(&frame, "Left-Pane Metadata");
    let (show_cell, _) = choice_cells(container);

    render_frame_shapes(&mut shell, &ctx, click_at(show_cell.center()));
    // The frame after the click, painted from the chosen setting.
    let frame = render_frame_shapes(&mut shell, &ctx, Vec::new());
    assert!(
        shell.settings().left_pane_metadata,
        "a click on Show did not store true"
    );
    assert_metadata_answer(&frame, true);

    let container = settings_container(&frame, "Left-Pane Metadata");
    let (_, hide_cell) = choice_cells(container);
    render_frame_shapes(&mut shell, &ctx, click_at(hide_cell.center()));
    let frame = render_frame_shapes(&mut shell, &ctx, Vec::new());
    assert!(
        !shell.settings().left_pane_metadata,
        "a click on Hide did not store false"
    );
    assert_metadata_answer(&frame, false);
}

/// The right-pane rows report their choices through their segments: Hide flips
/// the line-number flag off and hides the right pane, while the format
/// inventory ships hidden so Show turns it on and Hide turns it off again.
#[test]
fn clicks_on_the_right_pane_rows_pick_show_and_hide() {
    // One context for the whole workflow: egui hit-tests a frame's clicks
    // against the widgets the previous frame painted.
    let (mut shell, ctx, frame) = settled_settings_frame();
    let shown_percent = shell.settings().left_pane_percent;
    assert!(
        !shell.settings().right_pane_inventory,
        "the shipped format inventory choice is not Hide"
    );

    // Right-Pane Line Numbers: Show is the shipped choice, so Hide turns it off.
    let container = settings_container(&frame, "Right-Pane Line Numbers");
    let (_, hide_cell) = choice_cells(container);
    render_frame_shapes(&mut shell, &ctx, click_at(hide_cell.center()));
    let frame = render_frame_shapes(&mut shell, &ctx, Vec::new());
    assert!(
        !shell.settings().right_pane_line_numbers,
        "a click on Hide did not store false"
    );

    let container = settings_container(&frame, "Right-Pane Line Numbers");
    let (show_cell, _) = choice_cells(container);
    render_frame_shapes(&mut shell, &ctx, click_at(show_cell.center()));
    let frame = render_frame_shapes(&mut shell, &ctx, Vec::new());
    assert!(
        shell.settings().right_pane_line_numbers,
        "a click on Show did not store true"
    );

    // Right-Pane Visibility: Show is the shipped choice; the hidden choice
    // stores the 100 percent that leaves the right pane no width.
    let container = settings_container(&frame, "Right-Pane Visibility");
    let (_, hide_cell) = choice_cells(container);
    render_frame_shapes(&mut shell, &ctx, click_at(hide_cell.center()));
    let frame = render_frame_shapes(&mut shell, &ctx, Vec::new());
    assert_eq!(
        shell.settings().left_pane_percent,
        100,
        "a click on Hide did not hide the right pane"
    );

    let container = settings_container(&frame, "Right-Pane Visibility");
    let (show_cell, _) = choice_cells(container);
    render_frame_shapes(&mut shell, &ctx, click_at(show_cell.center()));
    assert_eq!(
        shell.settings().left_pane_percent,
        shown_percent,
        "a click on Show did not restore the right pane"
    );

    // Right-Pane Format Inventory: Hide is the shipped choice, so Show turns
    // it on and Hide turns it off again.
    let frame = render_frame_shapes(&mut shell, &ctx, Vec::new());
    let container = settings_container(&frame, "Right-Pane Format Inventory");
    let (show_cell, _) = choice_cells(container);
    render_frame_shapes(&mut shell, &ctx, click_at(show_cell.center()));
    let frame = render_frame_shapes(&mut shell, &ctx, Vec::new());
    assert!(
        shell.settings().right_pane_inventory,
        "a click on Show did not store true"
    );

    let container = settings_container(&frame, "Right-Pane Format Inventory");
    let (_, hide_cell) = choice_cells(container);
    render_frame_shapes(&mut shell, &ctx, click_at(hide_cell.center()));
    assert!(
        !shell.settings().right_pane_inventory,
        "a click on Hide did not store false"
    );
}

/// Whether a painted text is an Entry metadata line. Every composed line opens
/// with the age, whatever the Entry's Kind, size unit or view-only tail.
fn is_metadata_line(text: &PaintedText) -> bool {
    text.text.contains(" ago · ")
}

/// The setting hides only the History pane's metadata line: under Hide the
/// row paints its entry text alone, while the Details pane keeps its line.
#[test]
fn the_metadata_setting_hides_only_the_history_rows_metadata_line() {
    for visible in [false, true] {
        let settings = Settings {
            left_pane_metadata: visible,
            ..Settings::default()
        };
        let mut shell = shell_with_marked_entry_and_settings("alpha", settings);
        let texts = render_frame(&mut shell, &frame_context(), Vec::new());
        let split_x = panes_split_x(&shell);

        let history: Vec<&PaintedText> = texts
            .iter()
            .filter(|text| text.centre.x < split_x)
            .collect();
        assert!(
            history.iter().any(|text| text.text == "alpha"),
            "the History pane painted no entry text (visible {visible})"
        );
        assert_eq!(
            history.iter().any(|text| is_metadata_line(text)),
            visible,
            "the History pane's metadata line did not follow the setting (visible {visible})"
        );

        let details: Vec<&PaintedText> = texts
            .iter()
            .filter(|text| text.centre.x >= split_x)
            .collect();
        assert!(
            details.iter().any(|text| is_metadata_line(text)),
            "the Details pane hid its metadata line (visible {visible})"
        );
    }
}

/// White-Space Hints keep the old shown/hidden rendering: the true setting
/// marks hintable whitespace in both panes, and the false setting paints no
/// mark glyphs.
#[test]
fn the_white_space_hints_setting_marks_both_panes_only_when_true() {
    const ENTRY: &str = "  alpha\tbeta  ";
    for enabled in [false, true] {
        let settings = Settings {
            white_space_hints: enabled,
            ..Settings::default()
        };
        let mut shell = shell_with_marked_entry_and_settings(ENTRY, settings);
        let texts = render_frame(&mut shell, &frame_context(), Vec::new());
        let split_x = panes_split_x(&shell);
        let marks_painted = |glyph: char, history: bool| {
            texts.iter().any(|text| {
                text.text == glyph.to_string()
                    && if history {
                        text.centre.x < split_x
                    } else {
                        text.centre.x >= split_x
                    }
            })
        };

        for (pane, history) in [("History", true), ("Details", false)] {
            for glyph in [HINT_GLYPH, TAB_HINT_GLYPH] {
                assert_eq!(
                    marks_painted(glyph, history),
                    enabled,
                    "the {pane} pane's {glyph:?} mark did not follow white_space_hints {enabled}"
                );
            }
        }
    }
}

#[derive(Clone, Copy)]
enum PaintedPane {
    History,
    Details,
}

impl PaintedPane {
    fn contains(self, split_x: f32, centre_x: f32) -> bool {
        match self {
            Self::History => centre_x < split_x,
            Self::Details => centre_x >= split_x,
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::History => "History",
            Self::Details => "Details",
        }
    }
}

/// The hint-mark shapes painted in one pane: marks are separate text shapes
/// whose whole text is one of the two hint glyphs.
fn hint_marks_in_pane(texts: &[PaintedText], split_x: f32, pane: PaintedPane) -> Vec<&PaintedText> {
    texts
        .iter()
        .filter(|text| {
            pane.contains(split_x, text.centre.x)
                && (text.text == HINT_GLYPH.to_string() || text.text == TAB_HINT_GLYPH.to_string())
        })
        .collect()
}

/// Asserts neither pane paints any hint-mark shape for `entry`.
fn assert_no_hint_marks_in_either_pane(texts: &[PaintedText], split_x: f32, entry: &str) {
    for pane in [PaintedPane::History, PaintedPane::Details] {
        let marks = hint_marks_in_pane(texts, split_x, pane);
        assert!(
            marks.is_empty(),
            "the {} pane painted hint marks {:?} for {entry:?}",
            pane.label(),
            marks
                .iter()
                .map(|mark| mark.text.as_str())
                .collect::<Vec<_>>(),
        );
    }
}

/// Asserts the selected pane paints both the space and tab hint marks.
fn assert_pane_paints_both_hint_marks(
    texts: &[PaintedText],
    split_x: f32,
    pane: PaintedPane,
    entry: &str,
) {
    let marks = hint_marks_in_pane(texts, split_x, pane);
    for glyph in [HINT_GLYPH, TAB_HINT_GLYPH] {
        assert!(
            marks.iter().any(|mark| mark.text == glyph.to_string()),
            "the {} pane painted no {glyph:?} mark for {entry:?}",
            pane.label(),
        );
    }
}

/// One non-text CapturedContent with no retained representations, identified
/// by its Display text.
fn non_text_content(display: &str, kind: Kind) -> CapturedContent {
    CapturedContent::new(
        display,
        kind,
        Bundle::default(),
        None,
        ContentFingerprint::of_display_text(display),
    )
}

/// One realistic entry for each non-text Kind, every Display text carrying
/// hintable whitespace in its icon/header prefix or label separators.
fn non_text_entries() -> Vec<(&'static str, CapturedContent)> {
    vec![
        ("RichText", non_text_content("HTML Format", Kind::RichText)),
        (
            "Image",
            image_content("\u{f4e5} Image: 800×600, PNG", Vec::new()),
        ),
        ("Files", files_content("\u{f4a5} Files:\na.txt\nb.txt")),
        ("Other", non_text_content("PNG, DataObject", Kind::Other)),
    ]
}

/// While White-Space Hints are on, every non-text Kind paints no space or tab
/// mark in either pane even though its Display text carries hintable whitespace.
#[test]
fn non_text_entries_paint_no_white_space_hints_in_either_pane() {
    let settings = Settings {
        white_space_hints: true,
        ..Settings::default()
    };
    for (label, content) in non_text_entries() {
        let mut shell = shell_with_captured_content(content, settings.clone());
        let texts = render_frame(&mut shell, &frame_context(), Vec::new());
        let split_x = panes_split_x(&shell);
        assert_no_hint_marks_in_either_pane(&texts, split_x, label);
    }
}

/// Kind Text marks survive turning Right-Pane Line Numbers off: both panes
/// still paint both marks, and the Details pane paints the whole entry through
/// its single-label path.
#[test]
fn kind_text_hints_survive_turning_line_numbers_off() {
    const ENTRY: &str = "  alpha\tbeta\n gamma  ";
    let settings = Settings {
        white_space_hints: true,
        right_pane_line_numbers: false,
        ..Settings::default()
    };
    let mut shell = shell_with_marked_entry_and_settings(ENTRY, settings);
    let texts = render_frame(&mut shell, &frame_context(), Vec::new());
    let split_x = panes_split_x(&shell);

    find_details_text(&texts, &shell, ENTRY);
    for pane in [PaintedPane::History, PaintedPane::Details] {
        assert_pane_paints_both_hint_marks(&texts, split_x, pane, ENTRY);
    }
}

/// Kind Text marks survive hiding the right pane: the History pane still
/// paints both marks, and the hidden Details pane paints no content.
#[test]
fn kind_text_hints_survive_hiding_the_right_pane() {
    const ENTRY: &str = "  alpha\tbeta  ";
    let settings = Settings {
        white_space_hints: true,
        left_pane_percent: 100,
        ..Settings::default()
    };
    let mut shell = shell_with_marked_entry_and_settings(ENTRY, settings);
    let texts = render_frame(&mut shell, &frame_context(), Vec::new());
    let split_x = panes_split_x(&shell);

    let details_texts: Vec<&str> = texts
        .iter()
        .filter(|text| text.centre.x >= split_x)
        .map(|text| text.text.as_str())
        .collect();
    assert!(
        details_texts.is_empty(),
        "the hidden Details pane painted {details_texts:?}"
    );
    assert_pane_paints_both_hint_marks(&texts, split_x, PaintedPane::History, ENTRY);
}

/// With the right pane hidden, non-text entries still paint no hint marks in
/// the visible History pane.
#[test]
fn non_text_entries_paint_no_hints_when_the_right_pane_is_hidden() {
    let settings = Settings {
        white_space_hints: true,
        left_pane_percent: 100,
        ..Settings::default()
    };
    for (label, content) in non_text_entries() {
        let mut shell = shell_with_captured_content(content, settings.clone());
        let texts = render_frame(&mut shell, &frame_context(), Vec::new());
        let split_x = panes_split_x(&shell);
        assert_no_hint_marks_in_either_pane(&texts, split_x, label);
    }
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

#[test]
fn gear_settings_changes_stay_live_through_done_and_persist_at_hide() {
    let settings = Settings {
        window_width: 900,
        window_height: 700,
        interface_scale_percent: 150,
        ..Settings::default()
    };
    let sentinel = "# untouched settings\n";
    let (_dir, path, store, mut shell) = store_backed_shell_with_sentinel(settings, sentinel);
    let ctx = frame_context();

    let gear_centre = painted_text(&mut shell, &ctx, GEAR_GLYPH).centre;
    render_frame(&mut shell, &ctx, click_at(gear_centre));
    assert!(shell.settings_open());

    render_frame(&mut shell, &ctx, Vec::new());
    let frame = render_frame_shapes(&mut shell, &ctx, Vec::new());
    let container = settings_container(&frame, "White-Space Hints");
    let (_, hide_cell) = choice_cells(container);
    render_frame_shapes(&mut shell, &ctx, click_at(hide_cell.center()));
    assert!(!shell.settings().white_space_hints);
    assert_eq!(std::fs::read_to_string(&path).unwrap(), sentinel);

    let live = render_frame_shapes(&mut shell, &ctx, Vec::new());
    assert_eq!(
        choice_text(&live, "White-Space Hints", "Hide").colour,
        Color32::WHITE,
        "the clicked Hide choice is not painted active before leaving settings"
    );
    assert_eq!(std::fs::read_to_string(&path).unwrap(), sentinel);

    render_frame(&mut shell, &ctx, click_at(gear_centre));
    assert!(!shell.settings_open());
    assert!(!shell.settings().white_space_hints);
    assert_eq!(std::fs::read_to_string(&path).unwrap(), sentinel);

    shell.logic(
        &ctx,
        FrameEvents {
            focus_lost: true,
            ..Default::default()
        },
    );
    assert!(shell.is_hidden());
    let persisted = store.load();
    assert!(!persisted.white_space_hints);
    assert_eq!(persisted.window_width, 900);
    assert_eq!(persisted.window_height, 700);
    assert_eq!(persisted.interface_scale_percent, 150);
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

/// Asserts no painted History-pane text carries a label-selection highlight.
fn assert_no_history_selection_highlight(frame: &PaintedFrame, shell: &UiShell) {
    let split_x = panes_split_x(shell);
    let highlighted: Vec<&str> = frame
        .texts
        .iter()
        .filter(|text| text.centre.x < split_x && text.selection_highlight)
        .map(|text| text.text.as_str())
        .collect();
    assert!(
        highlighted.is_empty(),
        "the History pane painted selection highlights on {highlighted:?}"
    );
}

/// Drags from `from` to `to` through the History pane frame by frame and
/// asserts no painted History-pane text carries a selection highlight during
/// the drag or after release. Returns the released frame.
fn drag_history_without_selection(
    shell: &mut UiShell,
    ctx: &eframe::egui::Context,
    from: Pos2,
    to: Pos2,
) -> PaintedFrame {
    render_frame_shapes(shell, ctx, press_at(from));
    let dragged = render_frame_shapes(shell, ctx, vec![Event::PointerMoved(to)]);
    assert_no_history_selection_highlight(&dragged, shell);
    let released = render_frame_shapes(shell, ctx, release_at(to));
    assert_no_history_selection_highlight(&released, shell);
    released
}

/// A drag from one History row's text into the next row's text selects
/// nothing: neither row carries a selection highlight and the copy key copies
/// nothing, metadata line included.
#[test]
fn a_drag_across_history_rows_selects_and_copies_nothing() {
    let mut shell = shell_with_entry_metadata();
    // One context for the whole drag: egui hit-tests a frame's presses
    // against the widgets the previous frame painted.
    let ctx = frame_context();

    // One settled frame, so the press frames hit-test the rows' widgets.
    let frame = render_frame_shapes(&mut shell, &ctx, Vec::new());
    let first_row = find_history_text(&frame.texts, &shell, "beta");
    let second_row = find_history_text(&frame.texts, &shell, "alpha");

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
    drag_history_without_selection(&mut shell, &ctx, press, drag_to);

    // The copy key on a settled frame, as Ctrl-C arrives.
    let copied = copied_texts(&mut shell, &ctx, vec![Event::Copy]);
    assert!(
        copied.is_empty(),
        "a drag across History rows issued copies: {copied:?}"
    );
}

/// A drag within one History row selects nothing: the row carries no
/// selection highlight and the copy key copies nothing.
#[test]
fn a_drag_over_one_history_row_selects_and_copies_nothing() {
    let mut shell = shell_with_entry_metadata();
    let ctx = frame_context();

    let frame = render_frame_shapes(&mut shell, &ctx, Vec::new());
    let row = find_history_text(&frame.texts, &shell, "beta");

    let press = pos2(row.centre.x - row.width / 2.0 + 1.0, row.centre.y);
    let drag_to = pos2(row.centre.x + row.width / 2.0 - 1.0, row.centre.y);
    drag_history_without_selection(&mut shell, &ctx, press, drag_to);

    let copied = copied_texts(&mut shell, &ctx, vec![Event::Copy]);
    assert!(
        copied.is_empty(),
        "a drag within one History row issued copies: {copied:?}"
    );
}

/// The History rows' Entry text shares one left edge, clear of the Highlight
/// bar painted at the row's left edge. The edge is pinned literally at
/// 29 px — the panel margin (16), the pane inset (8) and the bar's width
/// (5) — so the composition itself is the assertion, not the constants.
#[test]
fn the_history_rows_share_one_text_column_clear_of_the_highlight_bar() {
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
        alpha_left, 29.0,
        "the Entry text column does not start at the panel margin, the pane inset and the Highlight bar's width"
    );
}

/// The highlighted row's one band in `frame`: the translucent rect at the
/// accent wash's alpha with the row's 3 px rounded corners. Both tones paint
/// a translucent band, so this locates either one.
fn highlight_band(frame: &PaintedFrame) -> &PaintedRect {
    let bands: Vec<&PaintedRect> = frame
        .rects
        .iter()
        // Alpha survives premultiplication, so the stored byte is the wash's
        // unmultiplied alpha.
        .filter(|rect| {
            rect.fill.a() == crate::ACCENT_ALPHA && rect.corner_radius == CornerRadius::same(3)
        })
        .collect();
    assert_eq!(
        bands.len(),
        1,
        "the frame paints {} translucent 3 px bands, not the highlighted row's one",
        bands.len()
    );
    bands[0]
}

/// The highlighted row's one bar in `frame`: the solid 5 px strip whose left
/// edge and height are the band's, so the bar spans exactly the band it marks.
/// Its tone is not read here: the band's reach is the contract under test.
fn highlight_bar<'a>(frame: &'a PaintedFrame, band: &PaintedRect) -> &'a PaintedRect {
    let bars: Vec<&PaintedRect> = frame
        .rects
        .iter()
        .filter(|rect| {
            rect.rect.min == band.rect.min
                && rect.rect.width() == 5.0
                && rect.rect.height() == band.rect.height()
                && rect.fill.a() == 255
        })
        .collect();
    assert_eq!(
        bars.len(),
        1,
        "the frame paints {} solid 5 px bars along the band's left edge, not one",
        bars.len()
    );
    bars[0]
}

/// Asserts the highlighted row paints no 1 px rim inside stroke around its
/// band rectangle.
fn assert_no_rim(frame: &PaintedFrame, band: &PaintedRect, context: &str) {
    let rims: Vec<&PaintedRect> = frame
        .rects
        .iter()
        .filter(|rect| {
            rect.rect == band.rect
                && rect.corner_radius == CornerRadius::same(3)
                && rect.stroke_width == 1.0
                && rect.stroke_kind == StrokeKind::Inside
                && rect.fill.a() == 0
        })
        .collect();
    assert!(
        rims.is_empty(),
        "{context}: the frame paints {} 1 px rims around the band",
        rims.len()
    );
}

/// The outer halo's blur width and tone alpha, from the soft Highlight aura.
const EXPECTED_HALO_BLUR: f32 = 10.0;
const EXPECTED_HALO_ALPHA: u8 = 47;
const EXPECTED_BAR_WIDTH: f32 = 5.0;
/// One inner-glow layer the highlighted row is expected to paint.
#[derive(Clone, Copy)]
struct ExpectedGlow {
    width: f32,
    alpha: u8,
}
/// The inner glow's stacked layers, in paint order.
const EXPECTED_INNER_GLOWS: [ExpectedGlow; 4] = [
    ExpectedGlow {
        width: 4.75,
        alpha: 7,
    },
    ExpectedGlow {
        width: 3.4,
        alpha: 10,
    },
    ExpectedGlow {
        width: 2.25,
        alpha: 15,
    },
    ExpectedGlow {
        width: 1.6,
        alpha: 19,
    },
];

/// `tone` at `alpha`, built independently in egui's stored premultiplied form.
fn expected_tone(tone: Color32, alpha: u8) -> Color32 {
    Color32::from_rgba_unmultiplied(tone.r(), tone.g(), tone.b(), alpha)
}

/// The rect shapes painted on the band's exact row rectangle at its 3 px
/// corner radius: the row's highlight shapes and row decoration.
fn row_shapes<'a>(frame: &'a PaintedFrame, band: &PaintedRect) -> Vec<&'a PaintedRect> {
    frame
        .rects
        .iter()
        .filter(|rect| rect.rect == band.rect && rect.corner_radius == CornerRadius::same(3))
        .collect()
}

/// The highlighted row's one outer halo in `frame`: a blurred rect at the
/// band rectangle with the aura's blur width and tone alpha.
fn highlight_halo<'a>(frame: &'a PaintedFrame, band: &PaintedRect) -> &'a PaintedRect {
    let halos: Vec<&PaintedRect> = row_shapes(frame, band)
        .into_iter()
        .filter(|rect| {
            (rect.blur_width - EXPECTED_HALO_BLUR).abs() <= 0.001
                && rect.fill.a() == EXPECTED_HALO_ALPHA
                && rect.stroke_width == 0.0
        })
        .collect();
    assert_eq!(
        halos.len(),
        1,
        "the frame paints {} outer halos around the band, not one",
        halos.len()
    );
    halos[0]
}

/// The halo's interior clear in `frame`: the panel fill over the exact band
/// rectangle at the row's 3 px corner radius.
fn highlight_clear<'a>(
    frame: &'a PaintedFrame,
    band: &PaintedRect,
    panel_fill: Color32,
) -> &'a PaintedRect {
    let clears: Vec<&PaintedRect> = row_shapes(frame, band)
        .into_iter()
        .filter(|rect| {
            rect.fill == panel_fill && rect.stroke_width == 0.0 && rect.blur_width == 0.0
        })
        .collect();
    assert_eq!(
        clears.len(),
        1,
        "the frame paints {} panel-fill clears over the band, not one",
        clears.len()
    );
    clears[0]
}

/// The highlighted row's inner-glow inside strokes in `frame`, in paint order.
fn highlight_inner_glows<'a>(frame: &'a PaintedFrame, band: &PaintedRect) -> Vec<&'a PaintedRect> {
    let glows: Vec<&PaintedRect> = row_shapes(frame, band)
        .into_iter()
        .filter(|rect| {
            rect.stroke_kind == StrokeKind::Inside
                && rect.fill.a() == 0
                && rect.blur_width == 0.0
                && EXPECTED_INNER_GLOWS
                    .iter()
                    .any(|glow| (rect.stroke_width - glow.width).abs() <= 0.001)
        })
        .collect();
    assert_eq!(
        glows.len(),
        EXPECTED_INNER_GLOWS.len(),
        "the frame paints {} inner-glow strokes around the band, not four",
        glows.len()
    );
    glows
}

/// Asserts the inner-glow strokes carry the aura layers in list order, in
/// `tone`.
fn assert_inner_glow_layers(glows: &[&PaintedRect], tone: Color32, context: &str) {
    for (index, (glow, expected)) in glows.iter().zip(EXPECTED_INNER_GLOWS.iter()).enumerate() {
        assert!(
            (glow.stroke_width - expected.width).abs() <= 0.001,
            "{context}: inner-glow layer {index} is {} px wide, not {} px",
            glow.stroke_width,
            expected.width
        );
        assert_eq!(
            glow.stroke_color,
            expected_tone(tone, expected.alpha),
            "{context}: inner-glow layer {index} is {:?}, not the tone at alpha {}",
            glow.stroke_color,
            expected.alpha
        );
    }
}

/// Asserts the aura, band and bar share the exact row rectangle, corner
/// radius and pinned stroke and blur geometry.
fn assert_highlight_geometry(
    band: &PaintedRect,
    halo: &PaintedRect,
    clear: &PaintedRect,
    glows: &[&PaintedRect],
    bar: &PaintedRect,
    context: &str,
) {
    assert_eq!(
        halo.rect, band.rect,
        "{context}: the outer halo spans {:?}, not the band's {:?}",
        halo.rect, band.rect
    );
    assert_eq!(
        halo.corner_radius,
        CornerRadius::same(3),
        "{context}: the halo corner radius is not the row's 3 px"
    );
    assert!(
        (halo.blur_width - EXPECTED_HALO_BLUR).abs() <= 0.001,
        "{context}: the outer halo blurs at {} px, not {EXPECTED_HALO_BLUR} px",
        halo.blur_width
    );
    assert_eq!(
        clear.rect, band.rect,
        "{context}: the interior clear spans {:?}, not the exact row rectangle {:?}",
        clear.rect, band.rect
    );
    assert_eq!(
        clear.corner_radius,
        CornerRadius::same(3),
        "{context}: the interior clear corner radius is not the row's 3 px"
    );
    for (layer, glow) in glows.iter().enumerate() {
        assert_eq!(
            glow.rect, band.rect,
            "{context}: inner-glow layer {layer} spans {:?}, not the band's {:?}",
            glow.rect, band.rect
        );
        assert_eq!(
            glow.corner_radius,
            CornerRadius::same(3),
            "{context}: inner-glow layer {layer} corner radius is not the row's 3 px"
        );
        assert_eq!(
            glow.stroke_kind,
            StrokeKind::Inside,
            "{context}: inner-glow layer {layer} is not an inside stroke"
        );
        assert_eq!(
            glow.fill.a(),
            0,
            "{context}: inner-glow layer {layer} has a fill"
        );
    }
    assert_eq!(
        bar.rect.min, band.rect.min,
        "{context}: the bar does not start at the band's left edge"
    );
    assert_eq!(
        bar.rect.width(),
        EXPECTED_BAR_WIDTH,
        "{context}: the Highlight bar is {} px wide, not {EXPECTED_BAR_WIDTH} px",
        bar.rect.width()
    );
    assert_eq!(
        bar.rect.height(),
        band.rect.height(),
        "{context}: the Highlight bar does not span the row height"
    );
    assert_eq!(
        bar.corner_radius,
        CornerRadius::same(3),
        "{context}: the bar corner radius is not the row's 3 px"
    );
    assert_eq!(
        bar.blur_width, 0.0,
        "{context}: the Highlight bar must not be blurred"
    );
}

/// Whether `rect` is one of the highlighted row's aura, band or bar
/// shapes, identified by its geometry and colour signature rather than by a
/// production constant.
fn is_highlight_shape(rect: &PaintedRect, panel_fill: Color32) -> bool {
    if rect.corner_radius != CornerRadius::same(3) {
        return false;
    }
    let band =
        rect.fill.a() == crate::ACCENT_ALPHA && rect.stroke_width == 0.0 && rect.blur_width == 0.0;
    let halo = rect.blur_width > 0.0;
    let clear = rect.fill == panel_fill && rect.stroke_width == 0.0 && rect.blur_width == 0.0;
    let bar = (rect.rect.width() - EXPECTED_BAR_WIDTH).abs() <= 0.01 && rect.fill.a() == 255;
    let stroke = rect.stroke_kind == StrokeKind::Inside
        && rect.fill.a() == 0
        && EXPECTED_INNER_GLOWS
            .iter()
            .any(|glow| (rect.stroke_width - glow.width).abs() <= 0.001);
    band || halo || clear || bar || stroke
}

/// Asserts `clip` lies within the History scroll viewport.
fn assert_clip_inside_viewport(clip: Rect, viewport: Rect, context: &str) {
    assert!(
        clip.min.x >= viewport.min.x - 0.5
            && clip.max.x <= viewport.max.x + 0.5
            && clip.min.y >= viewport.min.y - 0.5
            && clip.max.y <= viewport.max.y + 0.5,
        "{context}: clip rect {clip:?} extends beyond the History scroll viewport {viewport:?}"
    );
}

/// Asserts `clip` matches the History scroll viewport on every edge, within
/// the fractional rounding the layout introduces.
fn assert_clip_matches_viewport(clip: Rect, viewport: Rect, context: &str) {
    let close = |a: f32, b: f32| (a - b).abs() <= 0.5;
    assert!(
        close(clip.min.x, viewport.min.x)
            && close(clip.max.x, viewport.max.x)
            && close(clip.min.y, viewport.min.y)
            && close(clip.max.y, viewport.max.y),
        "{context}: clip rect {clip:?} does not match the History scroll viewport {viewport:?}"
    );
}

/// The panel fill the current theme paints behind the History rows.
fn current_panel_fill(ctx: &eframe::egui::Context) -> Color32 {
    ctx.style_of(ctx.theme()).visuals.panel_fill
}

/// A View-only Entry takes the theme neutral tone, but its band keeps the same
/// reach: in one 800x600 window a Restorable text row and a View-only Image row
/// paint the same band rect at the accent wash's alpha, with the same 5 px bar
/// along its left edge. Only the tone differs; the ink's readability over it is
/// judged by eye, not here.
#[test]
fn the_band_keeps_one_geometry_and_alpha_for_both_highlight_tones() {
    let mut text_shell = shell_with_marked_entry("alpha");
    let text_frame = render_frame_shapes(&mut text_shell, &frame_context(), Vec::new());

    let view_only = view_only_bitmap_content();
    let mut image_shell = shell_with_captured_content(view_only, Settings::default());
    let image_frame = render_frame_shapes(&mut image_shell, &frame_context(), Vec::new());

    let text_band = highlight_band(&text_frame);
    let image_band = highlight_band(&image_frame);
    assert_eq!(
        text_band.rect, image_band.rect,
        "the View-only band spans {:?}, not the Restorable band's {:?}",
        image_band.rect, text_band.rect,
    );
    assert_eq!(
        text_band.fill.a(),
        crate::ACCENT_ALPHA,
        "the Restorable band's wash is not at the accent wash's alpha"
    );
    assert_eq!(
        image_band.fill.a(),
        crate::ACCENT_ALPHA,
        "the View-only band's wash is not at the accent wash's alpha"
    );

    let text_bar = highlight_bar(&text_frame, text_band);
    let image_bar = highlight_bar(&image_frame, image_band);
    assert_eq!(
        text_bar.rect, image_bar.rect,
        "the View-only bar spans {:?}, not the Restorable bar's {:?}",
        image_bar.rect, text_bar.rect,
    );
}

/// The Highlight aura and band paint beneath the highlighted row's label,
/// marks and metadata, while the Highlight bar paints after them.
#[test]
fn the_highlight_band_paints_beneath_the_row_content_and_the_bar_after_it() {
    let settings = Settings {
        left_pane_metadata: true,
        white_space_hints: true,
        ..Settings::default()
    };
    let mut shell = shell_with_marked_entry_and_settings("alpha\tbeta ", settings);
    let ctx = frame_context();
    let frame = render_frame_shapes(&mut shell, &ctx, Vec::new());
    let band = highlight_band(&frame);
    let halo = highlight_halo(&frame, band);
    let clear = highlight_clear(&frame, band, current_panel_fill(&ctx));
    let glows = highlight_inner_glows(&frame, band);
    let bar = highlight_bar(&frame, band);
    assert_no_rim(&frame, band, "Restorable");
    let split_x = panes_split_x(&shell);
    let row_texts: Vec<&PaintedText> = frame
        .texts
        .iter()
        .filter(|text| text.centre.x < split_x && band.rect.contains(text.centre))
        .collect();

    let label = find_history_text(&frame.texts, &shell, "alpha\tbeta ");
    assert!(
        row_texts.iter().any(|text| text.text == label.text),
        "the band rect {:?} does not cover the row's label at {:?}",
        band.rect,
        label.centre
    );
    let marks = hint_marks_in_pane(&frame.texts, split_x, PaintedPane::History);
    assert!(
        marks.iter().any(|mark| band.rect.contains(mark.centre)),
        "the band rect {:?} covers none of the row's White-space hints",
        band.rect
    );
    assert!(
        row_texts.iter().any(|text| is_metadata_line(text)),
        "the band rect {:?} covers no metadata line",
        band.rect
    );

    assert!(
        halo.paint_index < clear.paint_index,
        "the outer halo at index {} is not before the interior clear at index {}",
        halo.paint_index,
        clear.paint_index
    );
    assert!(
        clear.paint_index < band.paint_index,
        "the interior clear at index {} is not before the Highlight band at index {}",
        clear.paint_index,
        band.paint_index
    );
    for (index, glow) in glows.iter().enumerate() {
        assert!(
            band.paint_index < glow.paint_index,
            "the Highlight band at index {} is not before inner-glow layer {index} at index {}",
            band.paint_index,
            glow.paint_index
        );
        if index > 0 {
            assert!(
                glows[index - 1].paint_index < glow.paint_index,
                "inner-glow layer {index} paints before the previous layer"
            );
        }
    }
    let mut underpaint = vec![
        ("outer halo".to_owned(), halo.paint_index),
        ("interior clear".to_owned(), clear.paint_index),
        ("Highlight band".to_owned(), band.paint_index),
    ];
    for (layer, glow) in glows.iter().enumerate() {
        underpaint.push((format!("inner-glow layer {layer}"), glow.paint_index));
    }
    for text in row_texts {
        for (name, shape_index) in &underpaint {
            assert!(
                *shape_index < text.paint_index,
                "the {name} painted at index {shape_index} is not before the row text {:?} at index {}",
                text.text,
                text.paint_index
            );
        }
        assert!(
            text.paint_index < bar.paint_index,
            "the row text {:?} at index {} is not before the Highlight bar at index {}",
            text.text,
            text.paint_index,
            bar.paint_index
        );
    }
}

/// A highlighted Restorable row paints no rim around its full row rectangle:
/// the aura alone marks the border, and only the bar paints after the content.
#[test]
fn a_restorable_highlighted_row_paints_no_rim_around_the_band() {
    let mut shell = shell_with_marked_entry("alpha");
    let frame = render_frame_shapes(&mut shell, &frame_context(), Vec::new());
    let band = highlight_band(&frame);
    let bar = highlight_bar(&frame, band);
    let label = find_history_text(&frame.texts, &shell, "alpha");

    assert_no_rim(&frame, band, "Restorable");
    assert!(
        label.paint_index < bar.paint_index,
        "the row text at index {} is not before the bar at index {}",
        label.paint_index,
        bar.paint_index
    );
}

/// A highlighted Restorable row paints the soft Highlight aura: an
/// accent-wash band, a blurred outer halo at accent alpha 47, a panel-fill
/// clear over the halo's interior, four inner-glow inside strokes in the
/// dimmed aura layers, and the solid 5 px accent bar, with no rim.
#[test]
fn a_restorable_highlighted_row_paints_the_soft_aura_band_and_bar() {
    let mut shell = shell_with_marked_entry("alpha");
    let ctx = frame_context();
    let frame = render_frame_shapes(&mut shell, &ctx, Vec::new());
    let band = highlight_band(&frame);
    let halo = highlight_halo(&frame, band);
    let panel_fill = current_panel_fill(&ctx);
    let clear = highlight_clear(&frame, band, panel_fill);
    let glows = highlight_inner_glows(&frame, band);
    let bar = highlight_bar(&frame, band);

    assert_highlight_geometry(band, halo, clear, &glows, bar, "Restorable");
    assert_no_rim(&frame, band, "Restorable");
    assert_eq!(band.corner_radius, CornerRadius::same(3));
    assert_eq!(
        band.fill,
        accent_fill(),
        "the Restorable band is {:?}, not the accent wash at alpha 64",
        band.fill
    );
    assert_eq!(band.blur_width, 0.0, "the band must not be blurred");
    assert_eq!(
        halo.fill,
        expected_tone(crate::ACCENT, EXPECTED_HALO_ALPHA),
        "the outer halo is {:?}, not the accent at alpha 47",
        halo.fill
    );
    assert_eq!(
        clear.fill, panel_fill,
        "the interior clear is {:?}, not the theme panel fill {panel_fill:?}",
        clear.fill
    );
    assert_inner_glow_layers(&glows, crate::ACCENT, "Restorable");
    assert_eq!(bar.fill, crate::ACCENT, "the bar is not solid accent");

    let viewport =
        expected_history_results_viewport(&ctx, window_rect(), shell.settings().left_pane_percent);
    for (name, rect) in [
        ("band", band),
        ("outer halo", halo),
        ("interior clear", clear),
        ("bar", bar),
    ] {
        assert_clip_inside_viewport(rect.clip_rect, viewport, &format!("Restorable {name}"));
    }
    for (layer, glow) in glows.iter().enumerate() {
        assert_clip_inside_viewport(
            glow.clip_rect,
            viewport,
            &format!("Restorable inner-glow layer {layer}"),
        );
    }
}

/// A highlighted View-only entry paints the same aura, band and bar geometry
/// as a Restorable row in the theme neutral tone, keeps the normal ink, and
/// takes no accent in any highlight shape.
#[test]
fn a_view_only_highlighted_row_paints_the_same_aura_geometry_in_the_neutral_tone() {
    for theme in [Theme::Dark, Theme::Light] {
        let mut restorable_shell = shell_with_marked_entry("alpha");
        let restorable_ctx = frame_context();
        restorable_ctx.set_theme(theme);
        let restorable_frame =
            render_frame_shapes(&mut restorable_shell, &restorable_ctx, Vec::new());
        let restorable_band = highlight_band(&restorable_frame);

        let view_only = view_only_bitmap_content();
        let mut shell = shell_with_captured_content(view_only, Settings::default());
        let ctx = frame_context();
        ctx.set_theme(theme);
        let frame = render_frame_shapes(&mut shell, &ctx, Vec::new());
        let band = highlight_band(&frame);
        let halo = highlight_halo(&frame, band);
        let panel_fill = ctx.style_of(theme).visuals.panel_fill;
        let clear = highlight_clear(&frame, band, panel_fill);
        let glows = highlight_inner_glows(&frame, band);
        let bar = highlight_bar(&frame, band);
        let neutral = ctx
            .style_of(theme)
            .visuals
            .widgets
            .noninteractive
            .fg_stroke
            .color;
        let normal_ink = ctx.style_of(theme).visuals.widgets.inactive.fg_stroke.color;

        let context = format!("{theme:?} View-only");
        assert_highlight_geometry(band, halo, clear, &glows, bar, &context);
        assert_no_rim(&frame, band, &context);
        assert_eq!(
            band.rect, restorable_band.rect,
            "{theme:?}: the View-only row geometry differs from the Restorable row"
        );
        assert_eq!(
            band.fill,
            expected_tone(neutral, crate::ACCENT_ALPHA),
            "{theme:?}: the View-only band is not the neutral wash at alpha 64"
        );
        assert_eq!(
            halo.fill,
            expected_tone(neutral, EXPECTED_HALO_ALPHA),
            "{theme:?}: the View-only halo is not the neutral at alpha 47"
        );
        assert_eq!(
            clear.fill, panel_fill,
            "{theme:?}: the View-only clear is not the theme panel fill"
        );
        assert_inner_glow_layers(&glows, neutral, &context);
        assert_eq!(
            bar.fill, neutral,
            "{theme:?}: the View-only bar is not the neutral tone"
        );

        assert_ne!(
            band.fill,
            accent_fill(),
            "{theme:?}: the View-only band takes the accent"
        );
        assert_ne!(
            bar.fill,
            crate::ACCENT,
            "{theme:?}: the View-only bar takes the accent"
        );
        assert_ne!(
            halo.fill,
            expected_tone(crate::ACCENT, EXPECTED_HALO_ALPHA),
            "{theme:?}: the View-only halo takes the accent"
        );
        for (layer, glow) in glows.iter().enumerate() {
            let accent_layer = expected_tone(crate::ACCENT, EXPECTED_INNER_GLOWS[layer].alpha);
            assert_ne!(
                glow.stroke_color, accent_layer,
                "{theme:?}: the View-only inner-glow layer {layer} takes the accent"
            );
        }

        let row = find_history_text(&frame.texts, &shell, "Image: CF_BITMAP");
        assert_eq!(
            row.colour, normal_ink,
            "{theme:?}: the View-only row ink is {:?}, not the normal ink {normal_ink:?}",
            row.colour
        );
    }
}

/// With no Highlighted entry — empty History or no Filter match — the History
/// pane paints none of the highlight shapes: band, halo, clear, inner glows
/// or bar.
#[test]
fn no_highlighted_entry_paints_no_highlight_shapes() {
    for state in EmptyState::ALL {
        let mut shell = shell_in_empty_state(state, Settings::default());
        let ctx = frame_context();
        let frame = render_frame_shapes(&mut shell, &ctx, Vec::new());
        let panel_fill = current_panel_fill(&ctx);
        let highlights: Vec<&PaintedRect> = frame
            .rects
            .iter()
            .filter(|rect| is_highlight_shape(rect, panel_fill))
            .collect();

        assert!(
            highlights.is_empty(),
            "{}: the frame paints highlight shapes {highlights:?}",
            state.label()
        );
    }
}

/// A highlighted Restorable row paints its History text in pure white in the
/// dark theme and black in the light theme, while the Details pane and
/// unhighlighted rows keep the theme's normal ink.
#[test]
fn a_highlighted_restorable_rows_ink_is_pure_in_both_themes() {
    for theme in [Theme::Dark, Theme::Light] {
        let mut shell = shell_with_entry_metadata();
        let ctx = frame_context();
        ctx.set_theme(theme);
        let frame = render_frame_shapes(&mut shell, &ctx, Vec::new());
        let normal_ink = ctx.style_of(theme).visuals.widgets.inactive.fg_stroke.color;
        let highlighted_ink = if theme == Theme::Dark {
            Color32::WHITE
        } else {
            Color32::BLACK
        };
        let highlighted = find_history_text(&frame.texts, &shell, "beta");
        let unhighlighted = find_history_text(&frame.texts, &shell, "alpha");
        let details = find_details_text(&frame.texts, &shell, "beta");

        assert_eq!(
            highlighted.colour, highlighted_ink,
            "{theme:?}: the highlighted History row's ink is {:?}, not {highlighted_ink:?}",
            highlighted.colour
        );
        assert!(
            !highlighted.glyph_colours.is_empty(),
            "{theme:?}: the highlighted History row paints no glyph vertices"
        );
        for colour in &highlighted.glyph_colours {
            assert_eq!(
                *colour, highlighted_ink,
                "{theme:?}: a highlighted History glyph is {colour:?}, not {highlighted_ink:?}"
            );
        }
        assert_eq!(
            unhighlighted.colour, normal_ink,
            "{theme:?}: an unhighlighted History row's ink changed to {:?}",
            unhighlighted.colour
        );
        assert_eq!(
            details.colour, normal_ink,
            "{theme:?}: the Details text ink changed to {:?}",
            details.colour
        );
    }
}

/// A highlighted View-only row keeps the theme's normal inactive ink in both
/// themes.
#[test]
fn a_highlighted_view_only_row_keeps_the_theme_normal_ink_in_both_themes() {
    for theme in [Theme::Dark, Theme::Light] {
        let view_only = view_only_bitmap_content();
        let mut shell = shell_with_captured_content(view_only, Settings::default());
        let ctx = frame_context();
        ctx.set_theme(theme);
        let frame = render_frame_shapes(&mut shell, &ctx, Vec::new());
        let normal_ink = ctx.style_of(theme).visuals.widgets.inactive.fg_stroke.color;
        let row = find_history_text(&frame.texts, &shell, "Image: CF_BITMAP");

        assert_eq!(
            row.colour, normal_ink,
            "{theme:?}: the View-only History row's ink is {:?}, not {normal_ink:?}",
            row.colour
        );
        for colour in &row.glyph_colours {
            assert_eq!(
                *colour, normal_ink,
                "{theme:?}: a View-only History glyph is {colour:?}, not {normal_ink:?}"
            );
        }
    }
}

/// A highlighted row renders its Match chips and White-space hints with their
/// normal colours and marks.
#[test]
fn match_chips_and_white_space_hints_render_unchanged_in_a_highlighted_row() {
    let settings = Settings {
        left_pane_metadata: true,
        white_space_hints: true,
        ..Settings::default()
    };
    for theme in [Theme::Dark, Theme::Light] {
        let mut shell = shell_with_marked_entry_and_settings("alpha\tbeta ", settings.clone());
        shell.picker.set_query("alp");
        let ctx = frame_context();
        ctx.set_theme(theme);
        let frame = render_frame_shapes(&mut shell, &ctx, Vec::new());
        let split_x = panes_split_x(&shell);
        let label = find_history_text(&frame.texts, &shell, "alpha\tbeta ");
        let highlighted_ink = if theme == Theme::Dark {
            Color32::WHITE
        } else {
            Color32::BLACK
        };

        assert!(
            label.background_colours.contains(&crate::MATCH_CHIP),
            "{theme:?}: the highlighted row's Match chip fill is missing: {:?}",
            label.background_colours
        );
        assert!(
            label.glyph_colours.contains(&crate::MATCH_INK),
            "{theme:?}: the highlighted row's Match ink is missing: {:?}",
            label.glyph_colours
        );
        assert!(
            label.glyph_colours.contains(&highlighted_ink),
            "{theme:?}: the highlighted row's unmatched ink {highlighted_ink:?} is missing: {:?}",
            label.glyph_colours
        );

        let weak = ctx.style_of(theme).visuals.weak_text_color();
        let marks = hint_marks_in_pane(&frame.texts, split_x, PaintedPane::History);
        for glyph in [HINT_GLYPH, TAB_HINT_GLYPH] {
            let mark = marks
                .iter()
                .find(|mark| mark.text == glyph.to_string())
                .unwrap_or_else(|| {
                    panic!("{theme:?}: the highlighted row paints no {glyph:?} hint mark")
                });
            assert_eq!(
                mark.colour, weak,
                "{theme:?}: the {glyph:?} hint mark is {:?}, not the weak text colour {weak:?}",
                mark.colour
            );
        }
    }
}

/// The row slot the pane measures is the pitch its rows are painted at: the
/// scroll area and the paging step both rely on the height being known
/// before any row is drawn.
#[test]
fn the_measured_row_height_is_the_painted_row_pitch() {
    for metadata in [false, true] {
        let settings = Settings {
            left_pane_metadata: metadata,
            ..Settings::default()
        };
        let mut shell = UiShell::new(SettingsKeeper::new(settings, None));
        settle_launch(&mut shell);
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
    settle_launch(&mut shell);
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

/// The History pane prepares only the characters its row can paint, not the
/// whole Display text: a 100 000-character entry's row carries a bounded
/// prefix. The row's mono pitch is about 7.8 pt at Body 13 px, so the ≈249 pt
/// wide row prepares ≈33 characters; the ceiling is generous so a borderline
/// metric change does not fail the test, while a caller that prepares the
/// whole text (or `usize::MAX`) does.
#[test]
fn a_huge_history_row_prepares_only_the_characters_it_paints() {
    let mut shell = shell_with_marked_entry(&"a".repeat(100_000));
    let texts = render_frame(&mut shell, &frame_context(), Vec::new());
    let split_x = panes_split_x(&shell);
    let rows: Vec<&PaintedText> = texts
        .iter()
        .filter(|text| {
            text.centre.x < split_x
                && !text.text.is_empty()
                && text.text.chars().all(|ch| ch == 'a')
        })
        .collect();

    assert_eq!(
        rows.len(),
        1,
        "the History pane paints {} all-'a' rows, not its one entry",
        rows.len()
    );
    let prepared = rows[0].text.chars().count();
    assert!(prepared > 0, "the History row prepared no characters");
    assert!(
        prepared <= 64,
        "the History row prepared {prepared} characters, past the roughly 33 its row paints"
    );
}

/// The History pane's huge whitespace row paints only the marks over the
/// window it prepares: the label text is the bounded prefix, and the marks
/// stay within it, rather than one mark per character of the whole Entry.
#[test]
fn a_huge_whitespace_history_row_paints_only_the_marks_over_its_window() {
    let mut shell = shell_with_marked_entry(&" ".repeat(100_000));
    let texts = render_frame(&mut shell, &frame_context(), Vec::new());
    let split_x = panes_split_x(&shell);
    let row = texts
        .iter()
        .find(|text| {
            text.centre.x < split_x
                && !text.text.is_empty()
                && text.text.chars().all(|ch| ch == ' ')
        })
        .expect("the History pane paints no whitespace-only row");
    let marks = texts
        .iter()
        .filter(|text| text.centre.x < split_x && text.text == HINT_GLYPH.to_string())
        .count();

    assert!(marks > 0, "the History row paints no space marks");
    assert!(
        marks <= row.text.chars().count(),
        "the row paints {marks} marks over a {}-character label",
        row.text.chars().count()
    );
    assert!(
        row.text.chars().count() < 1000,
        "the row's label carries {} characters: the prepared text is the whole entry, not its window",
        row.text.chars().count()
    );
}

/// Paging the Highlighted entry far down the list reveals it: a later frame
/// paints its row and no longer paints the first result, and the window it
/// paints is the one around the highlight rather than the top of History.
#[test]
fn paging_the_highlight_reveals_a_row_outside_the_initial_window() {
    let mut shell = UiShell::new(SettingsKeeper::new(Settings::default(), None));
    settle_launch(&mut shell);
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
    let content = find_details_text(&texts, &shell, "beta");
    let metadata = texts
        .iter()
        .find(|text| is_metadata_line(text) && text.centre.x > split_x)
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
        !text.contains(" ago"),
        "the copy took the metadata line: {text:?}"
    );
}

/// A drag over one History entry whose whitespace carries marks selects
/// nothing: the copy key copies neither the source slice nor a mark glyph,
/// no selection highlight is painted, and the White-Space Hints still paint
/// both mark glyphs over the row.
#[test]
fn a_drag_over_a_marked_history_entry_selects_nothing_and_keeps_its_marks() {
    const ENTRY: &str = "  alpha\tbeta  gamma  ";
    let mut shell = shell_with_marked_entry(ENTRY);
    // One context for the whole drag: egui hit-tests a frame's presses
    // against the widgets the previous frame painted.
    let ctx = frame_context();

    // One settled frame, so the press frames hit-test the row's widget.
    let settled = render_frame_shapes(&mut shell, &ctx, Vec::new());
    let split_x = panes_split_x(&shell);
    let row = find_history_text(&settled.texts, &shell, ENTRY);
    // The row is marked: the frame paints both mark glyphs over the
    // History pane as separate shapes, never inside the row's galley.
    let marks_painted = |frame: &PaintedFrame, glyph: char| {
        frame
            .texts
            .iter()
            .any(|text| text.text == glyph.to_string() && text.centre.x < split_x)
    };
    assert!(
        marks_painted(&settled, HINT_GLYPH),
        "the frame paints no space marks over the marked row"
    );
    assert!(
        marks_painted(&settled, TAB_HINT_GLYPH),
        "the frame paints no tab mark over the marked row"
    );

    // Press the row's first character and drag to its last character,
    // past the egui click threshold, then release.
    let press = pos2(row.centre.x - row.width / 2.0 + 1.0, row.centre.y);
    let drag_to = pos2(row.centre.x + row.width / 2.0 - 1.0, row.centre.y);
    let released = drag_history_without_selection(&mut shell, &ctx, press, drag_to);

    // The marks still paint over the row's whitespace after the drag.
    assert!(
        marks_painted(&released, HINT_GLYPH),
        "the drag removed the space marks over the marked row"
    );
    assert!(
        marks_painted(&released, TAB_HINT_GLYPH),
        "the drag removed the tab mark over the marked row"
    );

    // The copy key on a settled frame, as Ctrl-C arrives. Exact equality
    // would catch any mark glyph, but selection must copy nothing at all.
    let copied = copied_texts(&mut shell, &ctx, vec![Event::Copy]);
    assert!(
        copied.is_empty(),
        "a drag over a marked History row issued copies: {copied:?}"
    );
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
    let content = find_details_text(&texts, &shell, ENTRY);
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

/// A drag over Details text paints a selection highlight into its galley
/// mesh, unlike a History row drag. This pins the highlight detector to both
/// outcomes and guards that Display text stays selectable.
#[test]
fn a_drag_over_details_text_paints_a_selection_highlight() {
    let mut shell = shell_with_entry_metadata();
    let ctx = frame_context();

    let settled = render_frame_shapes(&mut shell, &ctx, Vec::new());
    let details = find_details_text(&settled.texts, &shell, "beta");
    assert!(
        !details.selection_highlight,
        "the Details text starts with a selection highlight"
    );

    let press = pos2(
        details.centre.x - details.width / 2.0 + 1.0,
        details.centre.y,
    );
    let drag_to = pos2(
        details.centre.x + details.width / 2.0 - 1.0,
        details.centre.y,
    );
    render_frame_shapes(&mut shell, &ctx, press_at(press));
    let dragged = render_frame_shapes(&mut shell, &ctx, vec![Event::PointerMoved(drag_to)]);
    assert!(
        find_details_text(&dragged.texts, &shell, "beta").selection_highlight,
        "a drag over Details text painted no selection highlight"
    );
    let released = render_frame_shapes(&mut shell, &ctx, release_at(drag_to));
    assert!(
        find_details_text(&released.texts, &shell, "beta").selection_highlight,
        "the Details selection highlight vanished on release"
    );
}

/// Clicking a History row highlights that Entry: the highlight moves to the
/// clicked row and its Highlight band, aura and bar span that row, not the
/// other.
#[test]
fn clicking_a_history_row_highlights_that_entry_with_band_bar() {
    let mut shell = shell_with_entry_metadata();
    let ctx = frame_context();

    let settled = render_frame_shapes(&mut shell, &ctx, Vec::new());
    let initial_band = highlight_band(&settled);
    let initial_bar = highlight_bar(&settled, initial_band);
    let initial_band_rect = initial_band.rect;
    let initial_bar_rect = initial_bar.rect;
    let alpha = find_history_text(&settled.texts, &shell, "alpha");
    assert_eq!(
        shell.picker.highlight(),
        Some(0),
        "the newer beta entry is not initially highlighted"
    );

    render_frame_shapes(&mut shell, &ctx, click_at(alpha.centre));
    let frame = render_frame_shapes(&mut shell, &ctx, Vec::new());

    assert_eq!(
        shell.picker.highlight(),
        Some(1),
        "clicking the alpha row did not move the highlight"
    );
    assert_eq!(
        shell
            .picker
            .highlighted()
            .expect("a highlighted entry")
            .display_text(),
        "alpha",
        "clicking the alpha row did not highlight alpha"
    );
    let band = highlight_band(&frame);
    let halo = highlight_halo(&frame, band);
    let panel_fill = current_panel_fill(&ctx);
    let clear = highlight_clear(&frame, band, panel_fill);
    let glows = highlight_inner_glows(&frame, band);
    let bar = highlight_bar(&frame, band);
    assert_no_rim(&frame, band, "clicked row");
    let alpha = find_history_text(&frame.texts, &shell, "alpha");
    let beta = find_history_text(&frame.texts, &shell, "beta");
    assert!(
        band.rect.contains(alpha.centre),
        "the Highlight band {:?} does not cover the clicked alpha row at {:?}",
        band.rect,
        alpha.centre,
    );
    assert!(
        !band.rect.contains(beta.centre),
        "the Highlight band {:?} still covers the beta row at {:?}",
        band.rect,
        beta.centre,
    );
    assert!(
        band.rect.min.y > beta.centre.y,
        "the Highlight band at {:?} is not on the lower alpha row below beta at {}",
        band.rect,
        beta.centre.y,
    );
    assert_eq!(
        halo.rect, band.rect,
        "the outer halo does not span the clicked row's Highlight band"
    );
    assert_eq!(
        clear.rect, band.rect,
        "the halo interior clear does not span the clicked row's Highlight band"
    );
    for (layer, glow) in glows.iter().enumerate() {
        assert_eq!(
            glow.rect, band.rect,
            "inner-glow layer {layer} does not span the clicked row's Highlight band"
        );
    }
    assert_eq!(
        bar.rect.min, band.rect.min,
        "the Highlight bar does not start at the clicked row's Highlight band corner"
    );
    assert!(
        band.rect != initial_band_rect,
        "the Highlight band stayed on the previous row at {:?}",
        initial_band_rect
    );
    assert!(
        bar.rect != initial_bar_rect,
        "the Highlight bar stayed on the previous row at {:?}",
        initial_bar_rect
    );
    assert!(
        !bar.rect.contains(beta.centre),
        "the Highlight bar {:?} still marks the previous beta row at {:?}",
        bar.rect,
        beta.centre
    );
    let stale: Vec<&PaintedRect> = frame
        .rects
        .iter()
        .filter(|rect| is_highlight_shape(rect, panel_fill))
        .filter(|rect| rect.rect == initial_band_rect || rect.rect == initial_bar_rect)
        .collect();
    assert!(
        stale.is_empty(),
        "the previous row at {:?} still paints highlight shapes {stale:?}",
        initial_band_rect
    );
}

/// The outer halo's blurred reach is clipped to the History pane's scroll
/// viewport at the pane edges, both for a row at the viewport's top-left edge
/// and for a row at its bottom edge.
#[test]
fn the_outer_halo_is_clipped_to_the_history_scroll_viewport_at_the_pane_edges() {
    let window = window_rect();
    let ctx = frame_context();

    let mut shell = shell_with_marked_entry("alpha");
    let frame = render_frame_shapes_in_window(window, &mut shell, &ctx, Vec::new());
    let band = highlight_band(&frame);
    let halo = highlight_halo(&frame, band);
    let viewport =
        expected_history_results_viewport(&ctx, window, shell.settings().left_pane_percent);
    let visual = halo.rect.expand(EXPECTED_HALO_BLUR / 2.0);
    assert!(
        visual.left() < viewport.left() && visual.top() < viewport.top(),
        "the top-left row's halo visual bounds {visual:?} do not reach past the viewport edge {viewport:?}"
    );
    assert_clip_matches_viewport(halo.clip_rect, viewport, "top-left row");

    let mut shell = UiShell::new(SettingsKeeper::new(Settings::default(), None));
    settle_launch(&mut shell);
    for index in 0..1_000u64 {
        shell.picker.capture(Capture::new(
            format!("entry {index:04}"),
            RecencyTime::new(Duration::from_secs(index + 1)),
        ));
    }
    let ctx = frame_context();
    render_frame_shapes_in_window(window, &mut shell, &ctx, Vec::new());
    let measure = shell
        .row_measure
        .expect("the pane measured its rows while painting them");
    let slot = measure.row_height + measure.gap;
    let edge_rank = ((measure.viewport / slot).ceil() as usize).saturating_sub(1);
    shell.picker.highlight_rank(edge_rank);
    let frame = render_frame_shapes_in_window(window, &mut shell, &ctx, Vec::new());
    let band = highlight_band(&frame);
    let halo = highlight_halo(&frame, band);
    let viewport =
        expected_history_results_viewport(&ctx, window, shell.settings().left_pane_percent);
    let visual = halo.rect.expand(EXPECTED_HALO_BLUR / 2.0);
    assert!(
        visual.bottom() > viewport.bottom(),
        "the bottom row's halo visual bounds {visual:?} do not reach past the viewport bottom {viewport:?}"
    );
    assert_clip_matches_viewport(halo.clip_rect, viewport, "bottom row");
}

/// Double-clicking a Restorable History row performs Selection through the
/// rendered pointer path: the row becomes highlighted and stages its write.
#[test]
fn double_clicking_a_restorable_history_entry_stages_a_selection() {
    let mut shell = shell_with_entry_metadata();
    let ctx = frame_context();

    let settled = render_frame_shapes(&mut shell, &ctx, Vec::new());
    let alpha = find_history_text(&settled.texts, &shell, "alpha");

    // Two clicks at the same point in consecutive frames, inside egui's
    // double-click delay.
    render_frame_shapes(&mut shell, &ctx, click_at(alpha.centre));
    render_frame_shapes(&mut shell, &ctx, click_at(alpha.centre));

    assert_eq!(
        shell.picker.highlight(),
        Some(1),
        "double-clicking the alpha row did not highlight it"
    );
    let write = shell
        .take_pending_write()
        .expect("double-clicking a Restorable row stages a write");
    assert_eq!(
        write.display_text(),
        "alpha",
        "double-clicking the alpha row staged the wrong entry"
    );
    assert!(
        shell.take_pending_write().is_none(),
        "double-clicking the alpha row staged more than one write"
    );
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
        .find(|text| is_metadata_line(text) && text.centre.x > split_x)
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

/// `count` numbered one-row lines, so a fixture's line count and each
/// painted line's index are readable from its text.
fn flat_lines(count: usize) -> String {
    (0..count)
        .map(|number| format!("line{number:05}"))
        .collect::<Vec<_>>()
        .join("\n")
}

/// A huge numbered Entry paints only the Logical lines its scroll viewport
/// shows: the painted text set is bounded by the viewport's rows, not by the
/// Entry's Line count. Each painted line is prepared on its own, and the
/// gutter still numbers the lines by their place in the Entry.
#[test]
fn a_huge_numbered_entry_paints_only_the_lines_its_viewport_shows() {
    const LINES: usize = 5_000;
    let text = flat_lines(LINES);
    let mut shell = shell_with_marked_entry(&text);
    let texts = render_frame(&mut shell, &frame_context(), Vec::new());
    let split_x = panes_split_x(&shell);

    let first = find_details_text(&texts, &shell, "line00000");
    let last = format!("line{:05}", LINES - 1);
    assert!(
        !texts
            .iter()
            .any(|text| text.centre.x > split_x && text.text == last),
        "the Details pane painted the last line of a {LINES}-line Entry"
    );

    // One content label and one gutter number per visible row, plus the
    // metadata line outside the scroll area and the line straddling the
    // viewport's bottom edge.
    let row_height = galley_height(first);
    let visible_rows = (first.clip_rect.height() / row_height).ceil() as usize + 2;
    let painted_details = texts.iter().filter(|text| text.centre.x > split_x).count();
    assert!(
        painted_details <= 2 * visible_rows + 2,
        "the Details pane painted {painted_details} texts for {visible_rows} visible rows"
    );
    assert!(
        painted_details * 10 < LINES,
        "the Details pane painted {painted_details} texts of a {LINES}-line Entry"
    );

    // The window starts at the first line, whose gutter number is 1.
    find_details_text(&texts, &shell, "1");
    // No painted shape is the whole Display text: the pane never prepares or
    // lays out the text as one value.
    assert!(
        texts
            .iter()
            .filter(|text| text.centre.x > split_x)
            .all(|text| text.text.len() < 256),
        "the Details pane painted a text longer than a line"
    );
}

/// The Line-number gutter's digit width follows the Entry's cached Line count,
/// not the lines the viewport paints: a 5 000-line Entry keeps a four-digit
/// column while its window shows only the first few dozen numbers, so its text
/// starts three digits further right than a two-line Entry's.
#[test]
fn the_gutter_digits_follow_the_entrys_full_line_count() {
    const LINES: usize = 5_000;
    let text = flat_lines(LINES);
    let mut shell = shell_with_marked_entry(&text);
    let ctx = frame_context();
    let texts = render_frame(&mut shell, &ctx, Vec::new());
    let long_left = find_details_text(&texts, &shell, "line00000").left;

    let mut short = shell_with_marked_entry("a\nb");
    let short_texts = render_frame(&mut short, &ctx, Vec::new());
    let short_left = find_details_text(&short_texts, &short, "a").left;

    let body = TextStyle::Body.resolve(&ctx.style_of(ctx.theme()));
    let digit_width =
        ctx.fonts_mut(|fonts| fonts.glyph_width(&FontId::new(body.size, body.family), '0'));
    assert!(
        long_left - short_left >= 2.5 * digit_width,
        "the four-digit gutter starts the text at {long_left}, only {} digits past the one-digit gutter's {short_left}",
        (long_left - short_left) / digit_width,
    );
}

/// Wrapped lines paint taller than their one-row estimate, yet the window
/// still fills the viewport with a contiguous run of lines: the paint loop
/// stops on the painted height, not on the estimated one.
#[test]
fn a_huge_entry_of_wrapped_lines_paints_a_contiguous_window() {
    const LINES: usize = 2_000;
    let text = (0..LINES)
        .map(|number| format!("line{number:04} {}", "wrapped ".repeat(20)))
        .collect::<Vec<_>>()
        .join("\n");
    let mut shell = shell_with_marked_entry(&text);
    let ctx = frame_context();
    let texts = render_frame(&mut shell, &ctx, Vec::new());
    let split_x = panes_split_x(&shell);

    let mut indexes: Vec<usize> = texts
        .iter()
        .filter(|text| text.centre.x > split_x && text.text.starts_with("line"))
        .map(|text| {
            text.text[4..8]
                .parse()
                .expect("a painted line carries its index")
        })
        .collect();
    indexes.sort_unstable();
    assert!(
        (3..40).contains(&indexes.len()),
        "the wrapped window painted {} lines",
        indexes.len()
    );
    assert_eq!(indexes[0], 0, "the window does not start at the first line");
    assert!(
        indexes.windows(2).all(|pair| pair[0] + 1 == pair[1]),
        "the painted lines are not contiguous: {indexes:?}"
    );
}

/// A Text CapturedContent with one recorded CF_UNICODETEXT format, so the
/// Details pane shows a Representation inventory under its numbered text.
fn text_with_unicode_inventory(display: &str) -> CapturedContent {
    CapturedContent::new(
        display,
        Kind::Text,
        Bundle::new(vec![Representation::with_role(
            13,
            "CF_UNICODETEXT",
            Some(5),
            None,
            FormatRole::Content,
        )]),
        None,
        ContentFingerprint::of_display_text(display),
    )
}

/// A numbered Entry's Representation inventory still follows the whole Display
/// text inside the scroll area: with the window covering every line, the block
/// begins one pane inset below the last line and shares the text's clip rect.
#[test]
fn a_numbered_entrys_inventory_follows_its_whole_text() {
    const DISPLAY: &str = "line one\nline two\nline three";
    let mut shell = shell_with_inventory_on(text_with_unicode_inventory(DISPLAY));
    let texts = render_frame(&mut shell, &frame_context(), Vec::new());

    let first = find_details_text(&texts, &shell, "line one");
    let last = find_details_text(&texts, &shell, "line three");
    let label = find_details_text(&texts, &shell, "CF_UNICODETEXT");
    assert_eq!(
        label.clip_rect, first.clip_rect,
        "the inventory is not painted inside the Display text's scroll area"
    );
    let text_bottom = last.top + galley_height(last);
    assert!(
        (label.top - text_bottom - PANE_INSET).abs() <= 0.5,
        "the inventory at {} is not one pane inset below the last line ending at {text_bottom}",
        label.top,
    );
}

/// The unnumbered Details text is windowed like the numbered one: with the
/// Line-number gutter off, a huge Entry still prepares and paints only the
/// Logical lines its viewport shows, not the whole Display text as one label.
#[test]
fn a_huge_unnumbered_entry_paints_only_the_lines_its_viewport_shows() {
    const LINES: usize = 5_000;
    let text = flat_lines(LINES);
    let settings = Settings {
        right_pane_line_numbers: false,
        ..Settings::default()
    };
    let mut shell = shell_with_marked_entry_and_settings(&text, settings);
    let texts = render_frame(&mut shell, &frame_context(), Vec::new());
    let split_x = panes_split_x(&shell);

    let first = find_details_text(&texts, &shell, "line00000");
    assert!(
        !texts
            .iter()
            .any(|text| text.centre.x > split_x && text.text == format!("line{:05}", LINES - 1)),
        "the unnumbered Details pane painted the last line of a {LINES}-line Entry"
    );
    let visible_rows = (first.clip_rect.height() / galley_height(first)).ceil() as usize + 2;
    let painted = texts.iter().filter(|text| text.centre.x > split_x).count();
    assert!(
        painted <= visible_rows + 1,
        "the unnumbered Details pane painted {painted} texts for {visible_rows} visible rows"
    );
    // No painted shape is the whole Display text: the pane never prepares or
    // lays out the text as one value.
    assert!(
        texts
            .iter()
            .filter(|text| text.centre.x > split_x)
            .all(|text| text.text.len() < 256),
        "the unnumbered Details pane painted a text longer than a line"
    );
}

/// The Details pane's wheel moves the numbered window: the first line leaves
/// the painted set, a later line takes the viewport's top with the number of
/// its place in the Entry, and the painted set stays bounded by the viewport.
#[test]
fn scrolling_the_numbered_details_text_paints_later_lines_with_their_numbers() {
    const LINES: usize = 5_000;
    let text = flat_lines(LINES);
    let mut shell = shell_with_marked_entry(&text);
    let ctx = frame_context();
    let split_x = panes_split_x(&shell);
    let first = render_frame(&mut shell, &ctx, Vec::new());
    let row_height = galley_height(find_details_text(&first, &shell, "line00000"));

    let pointer = pos2(split_x + 60.0, 300.0);
    render_frame(&mut shell, &ctx, move_to(pointer));
    let mut texts = render_frame(
        &mut shell,
        &ctx,
        vec![Event::MouseWheel {
            unit: MouseWheelUnit::Point,
            delta: vec2(0.0, -3_000.0),
            phase: TouchPhase::Move,
            source: eframe::egui::MouseWheelSource::Unknown,
            modifiers: Modifiers::NONE,
        }],
    );
    for _ in 0..20 {
        texts = render_frame(&mut shell, &ctx, Vec::new());
    }

    assert!(
        find_details_texts(&texts, &shell, "line00000").is_empty(),
        "the first line stayed painted after the pane scrolled"
    );
    let top_line = texts
        .iter()
        .filter(|text| text.centre.x > split_x && text.text.starts_with("line"))
        .min_by(|left, right| left.top.total_cmp(&right.top))
        .expect("the scrolled Details pane paints no line");
    let index: usize = top_line
        .text
        .trim_start_matches("line")
        .parse()
        .expect("a painted line carries its index");
    assert!(index > 50, "the pane scrolled only to line {index}");
    find_details_text(&texts, &shell, &(index + 1).to_string());

    let visible_rows = (top_line.clip_rect.height() / row_height).ceil() as usize + 2;
    let painted = texts.iter().filter(|text| text.centre.x > split_x).count();
    assert!(
        painted <= 2 * visible_rows + 2,
        "the scrolled pane painted {painted} texts for {visible_rows} visible rows"
    );
}

/// The reserved height of the unpainted lines keeps the scroll range: a wheel
/// to the far end reaches the last line and the inventory after it, both
/// inside the text's scroll area.
#[test]
fn the_numbered_details_scroll_reaches_the_last_line_and_inventory() {
    const LINES: usize = 2_000;
    let text = flat_lines(LINES);
    let mut shell = shell_with_inventory_on(text_with_unicode_inventory(&text));
    let ctx = frame_context();
    let split_x = panes_split_x(&shell);
    render_frame(&mut shell, &ctx, Vec::new());
    let pointer = pos2(split_x + 60.0, 300.0);
    render_frame(&mut shell, &ctx, move_to(pointer));
    render_frame(
        &mut shell,
        &ctx,
        vec![Event::MouseWheel {
            unit: MouseWheelUnit::Point,
            delta: vec2(0.0, -1.0e6),
            phase: TouchPhase::Move,
            source: eframe::egui::MouseWheelSource::Unknown,
            modifiers: Modifiers::NONE,
        }],
    );
    let mut texts = Vec::new();
    for _ in 0..20 {
        texts = render_frame(&mut shell, &ctx, Vec::new());
    }

    let last = find_details_text(&texts, &shell, &format!("line{:05}", LINES - 1));
    let label = find_details_text(&texts, &shell, "CF_UNICODETEXT");
    assert_eq!(
        label.clip_rect, last.clip_rect,
        "the inventory is not painted inside the Display text's scroll area at the end"
    );
    assert!(
        label.top > last.top,
        "the inventory at {} does not follow the last line at {}",
        label.top,
        last.top,
    );
}

/// One View-only bitmap entry fixture for the highlight tests.
fn view_only_bitmap_content() -> CapturedContent {
    image_content(
        "Image: CF_BITMAP",
        vec![Representation::with_role(
            2,
            "CF_BITMAP",
            None,
            None,
            FormatRole::Content,
        )],
    )
}

/// One Image CapturedContent for the Details pane fixtures, identified by its
/// Display text.
fn image_content(display: &str, representations: Vec<Representation>) -> CapturedContent {
    CapturedContent::new(
        display,
        Kind::Image,
        Bundle::new(representations),
        None,
        ContentFingerprint::of_display_text(display),
    )
}

/// One Files CapturedContent for the Details pane fixtures, its fingerprint
/// folded from the retained CF_HDROP block rather than the Display text.
fn files_content(display: &str) -> CapturedContent {
    let block: Arc<[u8]> = Arc::from(vec![0u8; 24]);
    let mut fingerprint = ContentFingerprint::builder();
    fingerprint.block(15, &block);
    CapturedContent::new(
        display,
        Kind::Files,
        Bundle::new(vec![Representation::with_role(
            15,
            "CF_HDROP",
            Some(24),
            Some(block),
            FormatRole::Content,
        )]),
        Some(2),
        fingerprint.finish(),
    )
}

/// The Details pane's inventory texts named `content`: the painted texts that
/// share the Display text's scroll clip and sit at or below its top, in top
/// order. States repeat, so a column needs every match, not the first.
fn inventory_texts<'a>(
    texts: &'a [PaintedText],
    shell: &UiShell,
    content: &str,
    display: &PaintedText,
) -> Vec<&'a PaintedText> {
    let mut found: Vec<&PaintedText> = find_details_texts(texts, shell, content)
        .into_iter()
        .filter(|text| text.clip_rect == display.clip_rect && text.top >= display.top)
        .collect();
    found.sort_by(|left, right| left.top.total_cmp(&right.top));
    found
}

/// Asserts that `column`'s texts share one left edge, returning it.
fn shared_left(column: &[&PaintedText], name: &str) -> f32 {
    let first = column
        .first()
        .unwrap_or_else(|| panic!("the inventory paints no {name} text"))
        .left;
    for text in column {
        assert!(
            (text.left - first).abs() <= 0.5,
            "the {name} column starts at {} and at {first}",
            text.left,
        );
    }
    first
}

/// The one inventory text named `content` in `display`'s scroll area.
fn one_inventory_text<'a>(
    texts: &'a [PaintedText],
    shell: &UiShell,
    content: &str,
    display: &PaintedText,
) -> &'a PaintedText {
    let mut found = inventory_texts(texts, shell, content, display);
    assert_eq!(
        found.len(),
        1,
        "the inventory paints {content:?} {} times",
        found.len()
    );
    found.remove(0)
}

/// Every inventory state text in `display`'s scroll area, in row order.
fn inventory_states<'a>(
    texts: &'a [PaintedText],
    shell: &UiShell,
    display: &PaintedText,
) -> Vec<&'a PaintedText> {
    let mut states = inventory_texts(texts, shell, "retained", display);
    states.extend(inventory_texts(texts, shell, "not retained", display));
    states.sort_by(|left, right| left.top.total_cmp(&right.top));
    states
}

/// A non-text Entry's Details pane lists its Representations in recorded
/// order as three columns that share their left edges, inside its scroll area
/// and below its Display text. The inventory is not selectable: a drag across
/// the Display text copies that text alone.
#[test]
fn the_details_pane_lists_the_representations_as_aligned_columns_inside_its_scroll_area() {
    const DISPLAY: &str = "Image: 32×32, PNG";
    let content = image_content(
        DISPLAY,
        vec![
            Representation::with_role(
                49354,
                "PNG",
                Some(1024),
                Some(Arc::from(vec![0u8; 1024])),
                FormatRole::Content,
            ),
            Representation::with_role(8, "CF_DIB", Some(45_000), None, FormatRole::Content),
            Representation::with_role(2, "CF_BITMAP", None, None, FormatRole::Content),
        ],
    );
    let mut shell = shell_with_inventory_on(content);
    let ctx = frame_context();
    let texts = render_frame(&mut shell, &ctx, Vec::new());
    let split_x = panes_split_x(&shell);

    let display = find_details_text(&texts, &shell, DISPLAY);
    let metadata = texts
        .iter()
        .find(|text| is_metadata_line(text) && text.centre.x >= split_x)
        .expect("the Details pane paints no metadata line");
    let labels = ["PNG", "CF_DIB", "CF_BITMAP"];
    let sizes = ["1 KiB", "43.9 KiB", "size unknown"];
    let states = ["retained", "not retained", "not retained"];
    let painted_labels: Vec<&PaintedText> = labels
        .iter()
        .map(|label| find_details_text(&texts, &shell, label))
        .collect();
    let painted_sizes: Vec<&PaintedText> = sizes
        .iter()
        .map(|size| one_inventory_text(&texts, &shell, size, display))
        .collect();
    let painted_states = inventory_states(&texts, &shell, display);
    assert_eq!(
        painted_states.len(),
        3,
        "the inventory does not paint one state per row"
    );
    for (index, state) in states.iter().enumerate() {
        assert_eq!(
            painted_states[index].text, *state,
            "row {index} paints the state {:?}, not {state:?}",
            painted_states[index].text,
        );
    }

    // The metadata line is painted outside the scroll area, above the whole
    // inventory block.
    assert!(
        painted_labels[0].top >= metadata.top + galley_height(metadata) - 0.5,
        "the inventory at {} does not sit below the Details metadata line ending at {}",
        painted_labels[0].top,
        metadata.top + galley_height(metadata),
    );
    // The inventory shares the Display text's clip rect, which begins below
    // the metadata line's: the block is painted inside the existing scroll
    // area, not after it.
    for text in painted_labels
        .iter()
        .chain(&painted_sizes)
        .chain(&painted_states)
    {
        assert_eq!(
            text.clip_rect, display.clip_rect,
            "the inventory text {:?} is not painted inside the Display text's scroll area",
            text.text,
        );
    }
    assert!(
        display.clip_rect.top() > metadata.clip_rect.top(),
        "the scroll area's clip does not begin below the Details metadata line"
    );

    // The three columns each share one left edge, and they run label, size,
    // state from left to right.
    let label_left = shared_left(&painted_labels, "label");
    let size_left = shared_left(&painted_sizes, "size");
    let state_left = shared_left(&painted_states, "state");
    assert!(
        label_left < size_left && size_left < state_left,
        "the columns do not run label, size, state from left to right: {label_left}, {size_left}, {state_left}"
    );
    // Both gaps are one space's advance in the quiet face, measured from the
    // installed font rather than copied as a pixel literal.
    let body_font = TextStyle::Body.resolve(&ctx.style_of(ctx.theme()));
    let quiet_font = FontId::new(crate::view::METADATA_FONT_SIZE, body_font.family);
    let space = ctx.fonts_mut(|fonts| fonts.glyph_width(&quiet_font, ' '));
    let label_right = painted_labels
        .iter()
        .map(|label| label.left + label.width)
        .fold(f32::MIN, f32::max);
    let size_right = painted_sizes
        .iter()
        .map(|size| size.left + size.width)
        .fold(f32::MIN, f32::max);
    assert!(
        (size_left - label_right - space).abs() <= 0.5,
        "the label and size columns are separated by {} px, not one space's {space} px",
        size_left - label_right,
    );
    assert!(
        (state_left - size_right - space).abs() <= 0.5,
        "the size and state columns are separated by {} px, not one space's {space} px",
        state_left - size_right,
    );

    // The inventory follows the Display text, one row per recorded
    // Representation in recorded order, starting one pane inset below it.
    let content_bottom = display.top + galley_height(display);
    assert!(
        (painted_labels[0].top - content_bottom - PANE_INSET).abs() <= 0.5,
        "the first inventory row at {} is not one pane inset below the content ending at {content_bottom}",
        painted_labels[0].top,
    );
    let mut previous_bottom = content_bottom + PANE_INSET;
    for (index, label) in painted_labels.iter().enumerate() {
        assert!(
            (painted_sizes[index].top - label.top).abs() <= 0.5,
            "row {index}'s size at {} does not share its label's first-line top at {}",
            painted_sizes[index].top,
            label.top,
        );
        assert!(
            label.top >= previous_bottom - 0.5,
            "the inventory row {:?} at {} does not sit below the previous row ending at {previous_bottom}",
            label.text,
            label.top,
        );
        previous_bottom = label.top + galley_height(label);
    }

    // A drag from the Display text down into the inventory selects only the
    // Display text: the inventory columns are not selectable.
    let press = pos2(
        display.centre.x - display.width / 2.0 + 1.0,
        display.centre.y,
    );
    let last = painted_labels[2];
    let drag_to = pos2(last.centre.x - last.width / 2.0 + 1.0, last.centre.y);
    copied_texts(&mut shell, &ctx, press_at(press));
    copied_texts(&mut shell, &ctx, vec![Event::PointerMoved(drag_to)]);
    copied_texts(&mut shell, &ctx, release_at(drag_to));

    let copied = copied_texts(&mut shell, &ctx, vec![Event::Copy]);
    assert_eq!(
        copied,
        vec![DISPLAY.to_owned()],
        "the copy is not the Display text alone"
    );
}

/// An Entry whose size the platform never reported still takes its place in
/// the size column: every size shares one left edge, and `size unknown` starts
/// there like any other size string.
#[test]
fn an_unknown_size_takes_its_place_in_the_size_column() {
    const DISPLAY: &str = "Image: CF_BITMAP";
    let content = image_content(
        DISPLAY,
        vec![
            Representation::with_role(2, "CF_BITMAP", None, None, FormatRole::Content),
            Representation::with_role(
                49354,
                "PNG",
                Some(1024),
                Some(Arc::from(vec![0u8; 1024])),
                FormatRole::Content,
            ),
        ],
    );
    let mut shell = shell_with_inventory_on(content);
    let ctx = frame_context();
    let texts = render_frame(&mut shell, &ctx, Vec::new());
    let display = find_details_text(&texts, &shell, DISPLAY);

    let unknown = one_inventory_text(&texts, &shell, "size unknown", display);
    let known = one_inventory_text(&texts, &shell, "1 KiB", display);
    let label = find_details_text(&texts, &shell, "CF_BITMAP");
    let state = one_inventory_text(&texts, &shell, "not retained", display);
    assert_eq!(
        unknown.clip_rect, display.clip_rect,
        "the unknown size is not painted inside the inventory's scroll area"
    );
    assert!(
        (unknown.left - known.left).abs() <= 0.5,
        "the unknown size starts at {} and the recorded size at {}",
        unknown.left,
        known.left,
    );
    assert!(
        label.left < unknown.left && unknown.left < state.left,
        "the size column does not sit between the label and state columns: {}, {}, {}",
        label.left,
        unknown.left,
        state.left,
    );
    // The size column is measured from its widest string, so `size unknown`
    // ends before the state column instead of crossing into it.
    assert!(
        unknown.left + unknown.width <= state.left + 0.5,
        "the unknown size ends at {} and crosses the state column at {}",
        unknown.left + unknown.width,
        state.left,
    );
}

/// A label wider than the width left for the label column wraps inside that
/// column: its galley takes several lines, the size and state stay on its
/// first line, and its right edge never crosses into the size column.
#[test]
fn an_over_wide_label_wraps_inside_its_column_without_moving_the_other_columns() {
    const DISPLAY: &str = "Image: PNG";
    // One unbroken run: the label has no space to break at, so only an
    // anywhere-wrap keeps it inside its column.
    let long_label = "W".repeat(200);
    let content = image_content(
        DISPLAY,
        vec![
            Representation::with_role(
                49354,
                long_label.clone(),
                Some(1024),
                Some(Arc::from(vec![0u8; 1024])),
                FormatRole::Content,
            ),
            Representation::with_role(8, "CF_DIB", Some(45_000), None, FormatRole::Content),
        ],
    );
    let mut shell = shell_with_inventory_on(content);
    let ctx = frame_context();
    let texts = render_frame(&mut shell, &ctx, Vec::new());
    let display = find_details_text(&texts, &shell, DISPLAY);

    let label = find_details_text(&texts, &shell, &long_label);
    let sizes = [
        one_inventory_text(&texts, &shell, "1 KiB", display),
        one_inventory_text(&texts, &shell, "43.9 KiB", display),
    ];
    let states = inventory_states(&texts, &shell, display);
    assert_eq!(
        states.len(),
        2,
        "the inventory does not paint one state per row"
    );
    let wrapped_size = sizes[0];
    let wrapped_state = states[0];

    assert!(
        galley_height(label) > galley_height(wrapped_size) + 0.5,
        "the label's galley is {} px tall, not taller than the size's {} px",
        galley_height(label),
        galley_height(wrapped_size),
    );
    assert!(
        (wrapped_size.top - label.top).abs() <= 0.5 && (wrapped_state.top - label.top).abs() <= 0.5,
        "the size at {} and state at {} do not share the label's first-line top at {}",
        wrapped_size.top,
        wrapped_state.top,
        label.top,
    );
    assert!(
        label.left + label.width <= wrapped_size.left + 0.5,
        "the wrapped label ends at {} and the size column starts at {}",
        label.left + label.width,
        wrapped_size.left,
    );
    // The columns stay uniform across the rows: the wrapped row's size and
    // state start where the short row's do.
    assert!(
        (sizes[1].left - wrapped_size.left).abs() <= 0.5
            && (states[1].left - wrapped_state.left).abs() <= 0.5,
        "the second row does not share the first row's columns"
    );
}

/// Each Entry measures its own inventory: an Entry with shorter labels starts
/// its size and state columns further left than one with longer labels, while
/// the rows within each Entry still align to one left edge per column.
#[test]
fn a_second_entry_aligns_its_own_columns_at_a_different_left_edge() {
    let short = image_content(
        "Image: PNG",
        vec![
            Representation::with_role(
                49354,
                "PNG",
                Some(1024),
                Some(Arc::from(vec![0u8; 1024])),
                FormatRole::Content,
            ),
            Representation::with_role(8, "CF_DIB", Some(45_000), None, FormatRole::Content),
        ],
    );
    let long = image_content(
        "Image: CF_UNICODETEXT",
        vec![
            Representation::with_role(
                13,
                "CF_UNICODETEXT",
                Some(2048),
                Some(Arc::from(vec![0u8; 2048])),
                FormatRole::Content,
            ),
            Representation::with_role(
                49354,
                "PNG",
                Some(1024),
                Some(Arc::from(vec![0u8; 1024])),
                FormatRole::Content,
            ),
        ],
    );
    let settings = Settings {
        right_pane_inventory: true,
        ..Settings::default()
    };
    let mut shell = UiShell::new(SettingsKeeper::new(settings, None));
    settle_launch(&mut shell);
    for content in [short, long] {
        shell.picker.capture(Capture::from_content(
            content,
            RecencyTime::new(Duration::from_secs(1)),
        ));
    }
    let ctx = frame_context();
    // The later capture is newest, so it holds rank 0.
    let short_texts = {
        shell.picker.highlight_rank(1);
        render_frame(&mut shell, &ctx, Vec::new())
    };
    let short_display = find_details_text(&short_texts, &shell, "Image: PNG");
    let short_sizes = [
        one_inventory_text(&short_texts, &shell, "1 KiB", short_display),
        one_inventory_text(&short_texts, &shell, "43.9 KiB", short_display),
    ];
    let short_states = inventory_states(&short_texts, &shell, short_display);
    assert_eq!(
        short_states.len(),
        2,
        "the short-label entry does not paint one state per row"
    );

    let long_texts = {
        shell.picker.highlight_rank(0);
        render_frame(&mut shell, &ctx, Vec::new())
    };
    let long_display = find_details_text(&long_texts, &shell, "Image: CF_UNICODETEXT");
    let long_sizes = [
        one_inventory_text(&long_texts, &shell, "2 KiB", long_display),
        one_inventory_text(&long_texts, &shell, "1 KiB", long_display),
    ];
    let long_states = inventory_states(&long_texts, &shell, long_display);
    assert_eq!(
        long_states.len(),
        2,
        "the long-label entry does not paint one state per row"
    );

    let short_size_left = shared_left(&short_sizes, "short entry's size");
    let short_state_left = shared_left(&short_states, "short entry's state");
    let long_size_left = shared_left(&long_sizes, "long entry's size");
    let long_state_left = shared_left(&long_states, "long entry's state");
    assert!(
        (short_size_left - long_size_left).abs() > 0.5,
        "both entries start their size column at {short_size_left}"
    );
    assert!(
        (short_state_left - long_state_left).abs() > 0.5,
        "both entries start their state column at {short_state_left}"
    );

    let short_label = find_details_text(&short_texts, &shell, "PNG");
    assert!(
        short_label.left < short_size_left && short_size_left < short_state_left,
        "the short-label entry's columns do not run label, size, state"
    );
    let long_label = find_details_text(&long_texts, &shell, "CF_UNICODETEXT");
    assert!(
        long_label.left < long_size_left && long_size_left < long_state_left,
        "the long-label entry's columns do not run label, size, state"
    );
}

#[test]
fn a_view_only_entry_explains_after_the_inventory_that_it_cannot_be_pasted_back() {
    const DISPLAY: &str = "Image: CF_BITMAP";
    let view_only = image_content(
        DISPLAY,
        vec![
            Representation::with_role(2, "CF_BITMAP", None, None, FormatRole::Content),
            Representation::with_role(8, "CF_DIB", Some(45_000), None, FormatRole::Content),
        ],
    );
    let mut shell = shell_with_inventory_on(view_only);
    let ctx = frame_context();
    let texts = render_frame(&mut shell, &ctx, Vec::new());

    let display = find_details_text(&texts, &shell, DISPLAY);
    let first = find_details_text(&texts, &shell, "CF_BITMAP");
    let last = find_details_text(&texts, &shell, "CF_DIB");
    let explanation = find_details_text(&texts, &shell, VIEW_ONLY_EXPLANATION);
    // The whole chain reads content, one gap, the inventory, one gap, the
    // explanation, with each block's gap in the pane inset and none doubled.
    let content_bottom = display.top + galley_height(display);
    assert!(
        (first.top - content_bottom - PANE_INSET).abs() <= 0.5,
        "the first inventory line at {} is not one pane inset below the content ending at {content_bottom}",
        first.top,
    );
    assert!(
        last.top >= first.top + galley_height(first) - 0.5,
        "the last inventory line at {} does not sit below the first ending at {}",
        last.top,
        first.top + galley_height(first),
    );
    // The explanation shares the Display text's clip rect, so it is painted
    // inside the same scroll area.
    assert_eq!(
        explanation.clip_rect, display.clip_rect,
        "the explanation is not painted inside the Display text's scroll area"
    );
    // The explanation starts one pane inset below the inventory's last line,
    // so the two blocks do not run together and the gap is not doubled.
    let inventory_bottom = last.top + galley_height(last);
    assert!(
        (explanation.top - inventory_bottom - PANE_INSET).abs() <= 0.5,
        "the explanation at {} is not one pane inset below the inventory ending at {inventory_bottom}",
        explanation.top,
    );

    // A drag from the Display text down to the explanation selects only the
    // Display text: neither the inventory nor the explanation is selectable.
    let press = pos2(
        display.centre.x - display.width / 2.0 + 1.0,
        display.centre.y,
    );
    let drag_to = pos2(
        explanation.centre.x - explanation.width / 2.0 + 1.0,
        explanation.centre.y,
    );
    copied_texts(&mut shell, &ctx, press_at(press));
    copied_texts(&mut shell, &ctx, vec![Event::PointerMoved(drag_to)]);
    copied_texts(&mut shell, &ctx, release_at(drag_to));
    let copied = copied_texts(&mut shell, &ctx, vec![Event::Copy]);
    assert_eq!(
        copied,
        vec![DISPLAY.to_owned()],
        "the copy took the inventory or the explanation"
    );

    let restorable = image_content(
        "Image: 32×32, PNG",
        vec![Representation::with_role(
            49354,
            "PNG",
            Some(1024),
            Some(Arc::from(vec![0u8; 1024])),
            FormatRole::Content,
        )],
    );
    let mut shell = shell_with_captured_content(restorable, Settings::default());
    let texts = render_frame(&mut shell, &frame_context(), Vec::new());
    let split_x = panes_split_x(&shell);
    assert!(
        !texts
            .iter()
            .any(|text| text.text == VIEW_ONLY_EXPLANATION && text.centre.x >= split_x),
        "a restorable Image Entry paints the View-only explanation"
    );
}

/// An Entry recording no Representation paints no inventory line and gets no
/// inventory gap: its content keeps the scroll area's top, and the View-only
/// explanation that follows keeps its single pane inset rather than a doubled
/// one.
#[test]
fn an_entry_without_an_inventory_gets_no_inventory_gap() {
    const DISPLAY: &str = "Other, Format 0x1234";
    let no_inventory = CapturedContent::new(
        DISPLAY,
        Kind::Other,
        Bundle::new(vec![]),
        None,
        ContentFingerprint::of_display_text(DISPLAY),
    );
    let mut shell = shell_with_inventory_on(no_inventory);
    let ctx = frame_context();
    let texts = render_frame(&mut shell, &ctx, Vec::new());
    let split_x = panes_split_x(&shell);
    let display = find_details_text(&texts, &shell, DISPLAY);
    let explanation = find_details_text(&texts, &shell, VIEW_ONLY_EXPLANATION);

    // The scroll area keeps no top margin, so today's content begins at its
    // clip top.
    let offset = display.top - display.clip_rect.top();
    assert!(
        offset.abs() <= 0.5,
        "the content without an inventory sits {offset} below its scroll area's clip top, not at its top"
    );

    // Nothing stands between the content and the explanation except the
    // explanation's own gap: an inventory gap for the absent inventory would
    // double it.
    let content_bottom = display.top + galley_height(display);
    assert!(
        (explanation.top - content_bottom - PANE_INSET).abs() <= 0.5,
        "the explanation at {} is not one pane inset below the inventory-less content ending at {content_bottom}",
        explanation.top,
    );
    assert_eq!(
        explanation.clip_rect, display.clip_rect,
        "the explanation is not painted inside the Display text's scroll area"
    );

    // No inventory line is painted: nothing but the explanation begins at or
    // below the content's bottom.
    assert!(
        !texts.iter().any(|text| text.centre.x > split_x
            && text.clip_rect == display.clip_rect
            && text.text != VIEW_ONLY_EXPLANATION
            && text.top >= content_bottom - 0.5),
        "an Entry with no recorded Representation paints an inventory line"
    );
}

/// The inventory setting drops the whole block without a restart: with it off
/// no inventory line is painted, and turning it back on brings every row back,
/// the first exactly one pane inset below the content. The dropped gap is
/// proven where a follower can see it, in the View-only test below.
#[test]
fn the_inventory_setting_hides_and_restores_the_block_without_a_restart() {
    const DISPLAY: &str = "Image: 32×32, PNG";
    let content = image_content(
        DISPLAY,
        vec![
            Representation::with_role(
                49354,
                "PNG",
                Some(1024),
                Some(Arc::from(vec![0u8; 1024])),
                FormatRole::Content,
            ),
            Representation::with_role(8, "CF_DIB", Some(45_000), None, FormatRole::Content),
            Representation::with_role(2, "CF_BITMAP", None, None, FormatRole::Content),
        ],
    );
    let settings = Settings {
        right_pane_inventory: false,
        ..Settings::default()
    };
    let mut shell = shell_with_captured_content(content, settings);
    let ctx = frame_context();
    let texts = render_frame(&mut shell, &ctx, Vec::new());
    let display = find_details_text(&texts, &shell, DISPLAY);

    for absent in [
        "PNG",
        "CF_DIB",
        "CF_BITMAP",
        "1 KiB",
        "43.9 KiB",
        "size unknown",
    ] {
        assert!(
            inventory_texts(&texts, &shell, absent, display).is_empty(),
            "the inventory off paints {absent:?} inside the Display text's scroll area"
        );
    }
    assert!(
        inventory_states(&texts, &shell, display).is_empty(),
        "the inventory off paints a state inside the Display text's scroll area"
    );

    // The same shell, no restart: the toggle reaches the pane through the
    // keeper and the next frame paints the block again.
    shell.handle_settings_event(
        &ctx,
        SettingsEvent::RightPaneInventory(true),
        crate::layout::panes_width(window_rect().width()),
    );
    let texts = render_frame(&mut shell, &ctx, Vec::new());
    let display = find_details_text(&texts, &shell, DISPLAY);
    let labels = ["PNG", "CF_DIB", "CF_BITMAP"];
    let sizes = ["1 KiB", "43.9 KiB", "size unknown"];
    let painted_labels: Vec<&PaintedText> = labels
        .iter()
        .map(|label| one_inventory_text(&texts, &shell, label, display))
        .collect();
    for size in sizes {
        one_inventory_text(&texts, &shell, size, display);
    }
    assert_eq!(
        inventory_states(&texts, &shell, display).len(),
        3,
        "the restored inventory does not paint one state per row"
    );

    let content_bottom = display.top + galley_height(display);
    assert!(
        (painted_labels[0].top - content_bottom - PANE_INSET).abs() <= 0.5,
        "the first restored inventory row at {} is not one pane inset below the content ending at {content_bottom}",
        painted_labels[0].top,
    );
}

/// With the inventory off, a View-only Entry still explains itself inside the
/// scroll area, one pane inset below the content because no inventory gap is
/// reserved, and its Details metadata line keeps the text and position it has
/// with the inventory on.
#[test]
fn a_view_only_entry_keeps_its_explanation_and_metadata_with_the_inventory_off() {
    const DISPLAY: &str = "Image: CF_BITMAP";
    let content = || {
        image_content(
            DISPLAY,
            vec![
                Representation::with_role(2, "CF_BITMAP", None, None, FormatRole::Content),
                Representation::with_role(8, "CF_DIB", Some(45_000), None, FormatRole::Content),
            ],
        )
    };
    let ctx = frame_context();

    let mut inventory_on_shell = shell_with_inventory_on(content());
    let inventory_on_texts = render_frame(&mut inventory_on_shell, &ctx, Vec::new());
    let inventory_on_split_x = panes_split_x(&inventory_on_shell);
    let inventory_on_metadata = inventory_on_texts
        .iter()
        .find(|text| is_metadata_line(text) && text.centre.x >= inventory_on_split_x)
        .expect("the Details pane paints no metadata line with the inventory on");

    let mut shell = shell_with_captured_content(
        content(),
        Settings {
            right_pane_inventory: false,
            ..Settings::default()
        },
    );
    let texts = render_frame(&mut shell, &ctx, Vec::new());
    let split_x = panes_split_x(&shell);
    let display = find_details_text(&texts, &shell, DISPLAY);
    let explanation = find_details_text(&texts, &shell, VIEW_ONLY_EXPLANATION);
    let metadata = texts
        .iter()
        .find(|text| is_metadata_line(text) && text.centre.x >= split_x)
        .expect("the Details pane paints no metadata line with the inventory off");

    assert_eq!(
        metadata.text, inventory_on_metadata.text,
        "the Details metadata line changed text with the inventory off"
    );
    assert!(
        (metadata.top - inventory_on_metadata.top).abs() <= 0.5,
        "the Details metadata line moved from {} to {} with the inventory off",
        inventory_on_metadata.top,
        metadata.top,
    );
    assert!(
        (metadata.left - inventory_on_metadata.left).abs() <= 0.5,
        "the Details metadata line moved from {} to {} with the inventory off",
        inventory_on_metadata.left,
        metadata.left,
    );

    assert_eq!(
        explanation.clip_rect, display.clip_rect,
        "the explanation is not painted inside the Display text's scroll area"
    );
    let content_bottom = display.top + galley_height(display);
    assert!(
        (explanation.top - content_bottom - PANE_INSET).abs() <= 0.5,
        "the explanation at {} is not one pane inset below the inventory-less content ending at {content_bottom}",
        explanation.top,
    );
}

/// Line numbers count a text Entry's Logical lines. Only a Kind Text Entry is
/// numbered, so a non-text Entry's gutter is absent even with the user setting
/// on, including a multi-line Files copy; a text Entry still paints its numbers.
#[test]
fn the_line_number_gutter_is_absent_for_non_text_entries_and_present_for_text() {
    const DISPLAY: &str = "Image: 32×32, PNG";
    let content = image_content(
        DISPLAY,
        vec![Representation::with_role(
            49354,
            "PNG",
            Some(1024),
            Some(Arc::from(vec![0u8; 1024])),
            FormatRole::Content,
        )],
    );
    let mut image_shell = shell_with_captured_content(content, Settings::default());
    let texts = render_frame(&mut image_shell, &frame_context(), Vec::new());
    let split_x = panes_split_x(&image_shell);

    // The Image's Display text is still painted in the Details pane.
    find_details_text(&texts, &image_shell, DISPLAY);
    assert!(
        !texts
            .iter()
            .any(|text| text.text == "1" && text.centre.x >= split_x),
        "an Image Entry paints a line-number gutter"
    );

    const FILES: &str = "Files:\nC:\\a.txt\nC:\\b.txt";
    let mut files_shell = shell_with_captured_content(files_content(FILES), Settings::default());
    let texts = render_frame(&mut files_shell, &frame_context(), Vec::new());
    let split_x = panes_split_x(&files_shell);
    assert!(
        !texts
            .iter()
            .any(|text| text.text == "1" && text.centre.x >= split_x),
        "a multi-line Files Entry paints a line-number gutter"
    );

    let mut text_shell = shell_with_marked_entry("alpha");
    let texts = render_frame(&mut text_shell, &frame_context(), Vec::new());
    let split_x = panes_split_x(&text_shell);
    assert!(
        texts
            .iter()
            .any(|text| text.text == "1" && text.centre.x >= split_x),
        "a text Entry paints no line-number gutter"
    );
}

/// The History pane paints one row per Entry, so a Files Entry's multi-line
/// Display text is flattened there: each line break is painted as a space. The
/// Details pane keeps the breaks, so the assertion is restricted to the text
/// left of the panes' split.
#[test]
fn the_history_row_paints_a_files_entrys_line_breaks_as_spaces() {
    const DISPLAY: &str = "Files:\nC:\\a.txt\nC:\\b.txt";
    const FLAT: &str = "Files: C:\\a.txt C:\\b.txt";
    let mut shell = shell_with_captured_content(files_content(DISPLAY), Settings::default());
    let texts = render_frame(&mut shell, &frame_context(), Vec::new());
    let split_x = panes_split_x(&shell);

    let rows: Vec<&PaintedText> = texts
        .iter()
        .filter(|text| text.text == FLAT && text.centre.x < split_x)
        .collect();
    assert_eq!(
        rows.len(),
        1,
        "the History pane does not paint the Files row as {FLAT:?}"
    );
    assert!(
        !texts
            .iter()
            .any(|text| text.text == DISPLAY && text.centre.x < split_x),
        "the History pane painted the Files row with its line break"
    );
}

/// An overlong History row stays on one visual line and truncates at the
/// pane's width instead of wrapping.
#[test]
fn a_long_history_row_stays_single_line_and_truncated() {
    let entry = "x".repeat(500);
    let mut shell = shell_with_marked_entry(&entry);
    let frame = render_frame_shapes(&mut shell, &frame_context(), Vec::new());
    let split_x = panes_split_x(&shell);

    let rows: Vec<&PaintedText> = frame
        .texts
        .iter()
        .filter(|text| text.centre.x < split_x && text.text.starts_with('x'))
        .collect();
    assert_eq!(
        rows.len(),
        1,
        "the History pane paints {} x-only rows, not its one entry",
        rows.len()
    );
    let row = rows[0];
    assert_eq!(
        row.rows, 1,
        "the History row wrapped onto {} visual rows",
        row.rows
    );
    assert!(
        row.elided,
        "the overlong History row was not truncated at its layout width"
    );
    assert!(
        row.left + row.width <= split_x,
        "the History row reaches {} past the left pane's edge at {split_x}",
        row.left + row.width,
    );
}

#[test]
fn empty_state_messages_keep_their_wording() {
    assert_eq!(NO_CLIPBOARD_HISTORY, "No clipboard history");
    assert_eq!(NO_MATCHES, "No matches");
}

#[test]
fn empty_history_paints_the_empty_history_message() {
    let mut shell = settled_shell();
    let ctx = frame_context();
    let frame = render_frame_shapes(&mut shell, &ctx, Vec::new());

    assert_history_paints_empty_state(&frame, &shell, Some(NO_CLIPBOARD_HISTORY));
}

#[test]
fn non_empty_history_with_no_filter_matches_paints_no_matches() {
    let mut shell = shell_with_marked_entry("alpha");
    shell.picker.set_query("does not match");
    let ctx = frame_context();
    let frame = render_frame_shapes(&mut shell, &ctx, Vec::new());

    assert_history_paints_empty_state(&frame, &shell, Some(NO_MATCHES));
}

#[test]
fn empty_history_with_a_query_or_toggled_filter_mode_keeps_the_empty_history_message() {
    let mut shell = settled_shell();
    shell.picker.set_query("does not match");
    let ctx = frame_context();

    let filtered = render_frame_shapes(&mut shell, &ctx, Vec::new());
    assert_history_paints_empty_state(&filtered, &shell, Some(NO_CLIPBOARD_HISTORY));

    shell.picker.toggle_mode();
    let toggled = render_frame_shapes(&mut shell, &ctx, Vec::new());
    assert_history_paints_empty_state(&toggled, &shell, Some(NO_CLIPBOARD_HISTORY));
}

#[test]
fn non_empty_history_with_results_paints_neither_empty_state_message() {
    let mut shell = shell_with_marked_entry("alpha");
    let ctx = frame_context();

    let unfiltered = render_frame_shapes(&mut shell, &ctx, Vec::new());
    assert_history_paints_empty_state(&unfiltered, &shell, None);

    shell.picker.set_query("alp");
    let matching = render_frame_shapes(&mut shell, &ctx, Vec::new());
    assert_history_paints_empty_state(&matching, &shell, None);
}

#[test]
fn empty_history_reports_no_row_measure() {
    let mut shell = settled_shell();
    let ctx = frame_context();
    render_frame_shapes(&mut shell, &ctx, Vec::new());

    assert!(
        shell.row_measure.is_none(),
        "an empty History reported a row measure"
    );
}

#[test]
fn a_previous_row_measure_survives_history_becoming_empty() {
    let mut shell = shell_with_marked_entry("alpha");
    let ctx = frame_context();
    render_frame_shapes(&mut shell, &ctx, Vec::new());
    let measure = shell
        .row_measure
        .expect("a non-empty History measured its rows");

    shell
        .picker
        .open_window(RecencyTime::new(Duration::from_secs(31 * 24 * 60 * 60)));
    assert!(
        shell.picker.is_history_empty(),
        "the last Entry did not age out"
    );
    let frame = render_frame_shapes(&mut shell, &ctx, Vec::new());

    assert_eq!(
        shell.row_measure,
        Some(measure),
        "an empty History replaced the cached row measure"
    );
    assert_history_paints_empty_state(&frame, &shell, Some(NO_CLIPBOARD_HISTORY));
}

/// The two empty-state situations, distinguished by History emptiness rather
/// than by the message text or query.
#[derive(Clone, Copy, Debug)]
enum EmptyState {
    EmptyHistory,
    NoMatches,
}

impl EmptyState {
    const ALL: [Self; 2] = [Self::EmptyHistory, Self::NoMatches];

    fn message(self) -> &'static str {
        match self {
            Self::EmptyHistory => NO_CLIPBOARD_HISTORY,
            Self::NoMatches => NO_MATCHES,
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::EmptyHistory => "empty History",
            Self::NoMatches => "no-match History",
        }
    }
}

const NO_MATCH_QUERY: &str = "does not match";

/// A fresh shell showing `state` under `settings`. The no-match state keeps a
/// populated History but sets both the typed query and the Picker query, so
/// frames with and without `logic` see the same no-match filter.
fn shell_in_empty_state(state: EmptyState, settings: Settings) -> UiShell {
    match state {
        EmptyState::EmptyHistory => {
            let mut shell = UiShell::new(SettingsKeeper::new(settings, None));
            settle_launch(&mut shell);
            shell
        }
        EmptyState::NoMatches => {
            let mut shell = shell_with_marked_entry_and_settings("alpha", settings);
            shell.query = NO_MATCH_QUERY.to_owned();
            shell.picker.set_query(NO_MATCH_QUERY);
            shell
        }
    }
}

/// The History pane's right edge in `window`, from the shell's stored
/// left-pane percentage and the shared pane geometry.
fn history_pane_right(shell: &UiShell, window: Rect) -> f32 {
    window.left()
        + PANEL_MARGIN
        + pane_layout(
            panes_width(window.width()),
            shell.settings().left_pane_percent,
        )
        .left
}

/// The History results viewport derived independently from the window and
/// layout constants: the panel margin, fixed filter row, the vertical strip's
/// inter-cell gap, pane split, the outer pane frame's right inset, the pane's
/// top and bottom insets, and the scroll area's reserved right content margin.
fn expected_history_results_viewport(
    ctx: &eframe::egui::Context,
    window: Rect,
    left_percent: u8,
) -> Rect {
    let pane_left = window.left() + PANEL_MARGIN;
    let strip_gap = ctx.style_of(ctx.theme()).spacing.item_spacing.y;
    let layout = pane_layout(panes_width(window.width()), left_percent);
    Rect::from_min_max(
        pos2(
            pane_left,
            window.top() + PANEL_MARGIN + FILTER_ROW_HEIGHT + strip_gap + PANE_INSET,
        ),
        pos2(
            pane_left + layout.left - PANE_INSET - SCROLL_CONTENT_MARGIN,
            window.bottom() - PANEL_MARGIN - PANE_INSET,
        ),
    )
}

/// The painted galley's screen-space bounds.
fn painted_text_bounds(painted: &PaintedText) -> Rect {
    Rect::from_min_max(
        pos2(painted.left, painted.top),
        pos2(
            painted.left + painted.width,
            painted.top + galley_height(painted),
        ),
    )
}

/// Asserts `state`'s one empty-state message is painted and its painted centre
/// sits at the results viewport's centre, with its whole bounds inside it.
fn assert_message_centred_in_history_viewport(
    frame: &PaintedFrame,
    shell: &UiShell,
    ctx: &eframe::egui::Context,
    window: Rect,
    state: EmptyState,
) {
    let message = state.message();
    assert_history_paints_empty_state(frame, shell, Some(message));
    let left_percent = shell.settings().left_pane_percent;
    let viewport = expected_history_results_viewport(ctx, window, left_percent);
    let painted = find_history_text(&frame.texts, shell, message);
    let bounds = painted_text_bounds(painted);
    assert!(
        (painted.centre.x - viewport.center().x).abs() <= 0.5,
        "{}: {message:?} centre x is {} in viewport {viewport:?} centred at {} (left pane {left_percent}%)",
        state.label(),
        painted.centre.x,
        viewport.center().x,
    );
    assert!(
        (painted.centre.y - viewport.center().y).abs() <= 0.5,
        "{}: {message:?} centre y is {} in viewport {viewport:?} centred at {} (left pane {left_percent}%)",
        state.label(),
        painted.centre.y,
        viewport.center().y,
    );
    assert!(
        bounds.min.x >= viewport.min.x - 0.5
            && bounds.max.x <= viewport.max.x + 0.5
            && bounds.min.y >= viewport.min.y - 0.5
            && bounds.max.y <= viewport.max.y + 0.5,
        "{}: {message:?} bounds {bounds:?} lie outside the results viewport {viewport:?} (left pane {left_percent}%)",
        state.label(),
    );
}

/// Asserts two painted messages have the same text, geometry, ink, clip and
/// selection state.
fn assert_same_painted_message(expected: &PaintedText, actual: &PaintedText, context: &str) {
    assert_eq!(
        actual.text, expected.text,
        "{context}: the painted text changed"
    );
    assert_eq!(
        actual.centre, expected.centre,
        "{context}: the painted centre moved from {:?} to {:?}",
        expected.centre, actual.centre
    );
    assert_eq!(
        actual.left, expected.left,
        "{context}: the painted left edge moved from {} to {}",
        expected.left, actual.left
    );
    assert_eq!(
        actual.top, expected.top,
        "{context}: the painted top edge moved from {} to {}",
        expected.top, actual.top
    );
    assert_eq!(
        actual.width, expected.width,
        "{context}: the painted width changed from {} to {}",
        expected.width, actual.width
    );
    assert_eq!(
        actual.colour, expected.colour,
        "{context}: the painted ink changed from {:?} to {:?}",
        expected.colour, actual.colour
    );
    assert_eq!(
        actual.clip_rect, expected.clip_rect,
        "{context}: the clip rect changed from {:?} to {:?}",
        expected.clip_rect, actual.clip_rect
    );
    assert_eq!(
        actual.selection_highlight, expected.selection_highlight,
        "{context}: the selection highlight changed from {} to {}",
        expected.selection_highlight, actual.selection_highlight
    );
    assert_eq!(
        actual.rows, expected.rows,
        "{context}: the visual row count changed from {} to {}",
        expected.rows, actual.rows
    );
    assert_eq!(
        actual.elided, expected.elided,
        "{context}: elision changed from {} to {}",
        expected.elided, actual.elided
    );
}

/// The painted rects intersecting `bounds`, in paint order.
fn rects_intersecting(frame: &PaintedFrame, bounds: Rect) -> Vec<&PaintedRect> {
    frame
        .rects
        .iter()
        .filter(|rect| rect.rect.intersects(bounds))
        .collect()
}

fn rect_signatures(rects: &[&PaintedRect]) -> Vec<String> {
    rects.iter().map(|rect| format!("{rect:?}")).collect()
}

/// The painted History scrollbar candidate rects: any rect wholly inside the
/// reserved scrollbar band beside the History pane's content and overlapping
/// the results viewport vertically. The pane background is far wider than the
/// band; the divider grip straddles the split and is not in the band.
fn history_scrollbar_rects<'a>(
    frame: &'a PaintedFrame,
    shell: &UiShell,
    ctx: &eframe::egui::Context,
    window: Rect,
) -> Vec<&'a PaintedRect> {
    let pane_right = history_pane_right(shell, window);
    let scroll_outer_right = pane_right - PANE_INSET;
    let band_left = scroll_outer_right - SCROLL_CONTENT_MARGIN;
    let band_right = scroll_outer_right;
    let viewport =
        expected_history_results_viewport(ctx, window, shell.settings().left_pane_percent);
    frame
        .rects
        .iter()
        .filter(|rect| {
            let r = rect.rect;
            r.left() >= band_left - 0.5
                && r.right() <= band_right + 0.5
                && r.width() > 0.0
                && r.bottom() > viewport.top()
                && r.top() < viewport.bottom()
                && r.center().x < pane_right - 0.5
        })
        .collect()
}

/// Asserts the History pane paints no scrollbar-shaped rect in its reserved
/// right band.
fn assert_no_history_scrollbar(
    frame: &PaintedFrame,
    shell: &UiShell,
    ctx: &eframe::egui::Context,
    window: Rect,
    context: &str,
) {
    let scrollbars = history_scrollbar_rects(frame, shell, ctx, window);
    assert!(
        scrollbars.is_empty(),
        "{context}: the History pane painted scrollbar rects {scrollbars:?}"
    );
}

/// Asserts every painted History-pane content shape in the results region
/// lies inside the results viewport. Full-pane backgrounds containing the
/// viewport are ignored; texts and smaller rects are checked.
fn assert_no_history_content_beyond_results_viewport(
    frame: &PaintedFrame,
    shell: &UiShell,
    ctx: &eframe::egui::Context,
    window: Rect,
    context: &str,
) {
    let viewport =
        expected_history_results_viewport(ctx, window, shell.settings().left_pane_percent);
    let split_x = history_pane_right(shell, window);
    let results_top = window.top()
        + PANEL_MARGIN
        + FILTER_ROW_HEIGHT
        + ctx.style_of(ctx.theme()).spacing.item_spacing.y;
    let inside = |bounds: Rect| {
        bounds.min.x >= viewport.min.x - 0.5
            && bounds.max.x <= viewport.max.x + 0.5
            && bounds.min.y >= viewport.min.y - 0.5
            && bounds.max.y <= viewport.max.y + 0.5
    };

    for text in &frame.texts {
        if text.centre.x < split_x && text.centre.y >= results_top {
            let bounds = painted_text_bounds(text);
            assert!(
                inside(bounds),
                "{context}: History-pane text {:?} bounds {bounds:?} extend beyond the results viewport {viewport:?}",
                text.text,
            );
        }
    }
    for rect in &frame.rects {
        let r = rect.rect;
        if rect.fill == Color32::TRANSPARENT && rect.stroke_width == 0.0 && rect.brush.is_none() {
            continue;
        }
        if r.center().y < results_top {
            continue;
        }
        // The divider's grip and the collapsed pane's edge grip are 6 px wide
        // rects hugging the split edge; they are pane chrome, not scrollable
        // History content. Wider rects near the split are still checked.
        if r.width() <= 6.0 && r.max.x > split_x - 4.0 && r.min.x < split_x + 4.0 {
            continue;
        }
        // The panel background contains the whole results viewport and spills
        // past the History pane into the Details side; it is a window surface,
        // not scrollable History content. A History content rect that merely
        // grew past the viewport stays left of the split and is still checked.
        if r.contains_rect(viewport) && r.max.x > split_x {
            continue;
        }
        assert!(
            inside(r),
            "{context}: History-pane rect {r:?} ({rect:?}) extends beyond the results viewport {viewport:?}",
        );
    }
}

/// One row height rounded to the pixel grid, matching how painted galleys
/// round their rows.
fn rounded_font_row_height(ctx: &eframe::egui::Context, font: &FontId) -> f32 {
    let pixels_per_point = ctx.pixels_per_point();
    let row_height = ctx.fonts_mut(|fonts| fonts.row_height(font));
    (row_height * pixels_per_point).round() / pixels_per_point
}

#[test]
fn both_empty_state_messages_are_centred_in_the_history_results_viewport() {
    let window = window_rect();
    for state in EmptyState::ALL {
        let mut shell = shell_in_empty_state(state, Settings::default());
        let ctx = frame_context();
        let frame = render_frame_shapes_in_window(window, &mut shell, &ctx, Vec::new());
        assert_message_centred_in_history_viewport(&frame, &shell, &ctx, window, state);
    }
}

#[test]
fn empty_state_messages_stay_centred_after_a_window_resize() {
    let default_window = window_rect();
    for state in EmptyState::ALL {
        let mut shell = shell_in_empty_state(state, Settings::default());
        let ctx = frame_context();

        let first = render_frame_shapes_in_window(default_window, &mut shell, &ctx, Vec::new());
        assert_message_centred_in_history_viewport(&first, &shell, &ctx, default_window, state);

        for resized in [
            Rect::from_min_size(pos2(0.0, 0.0), vec2(1040.0, 720.0)),
            Rect::from_min_size(pos2(0.0, 0.0), vec2(660.0, 500.0)),
        ] {
            let frame = render_frame_shapes_in_window(resized, &mut shell, &ctx, Vec::new());
            assert_message_centred_in_history_viewport(&frame, &shell, &ctx, resized, state);
        }
    }
}

#[test]
fn empty_state_messages_stay_centred_when_the_details_pane_collapses_or_the_divider_moves() {
    let window = window_rect();
    let panes_width = panes_width(window.width());
    for state in EmptyState::ALL {
        let mut shell = shell_in_empty_state(state, Settings::default());
        let ctx = frame_context();
        let before = render_frame_shapes_in_window(window, &mut shell, &ctx, Vec::new());
        assert_message_centred_in_history_viewport(&before, &shell, &ctx, window, state);

        // Collapse the Details pane on the same shell, then show it again.
        shell.handle_settings_event(&ctx, SettingsEvent::RightPane(false), panes_width);
        assert_eq!(
            shell.settings().left_pane_percent,
            rappel_core::HIDDEN_PERCENT,
            "{}: collapsing the Details pane did not hide it",
            state.label(),
        );
        let collapsed = render_frame_shapes_in_window(window, &mut shell, &ctx, Vec::new());
        assert_message_centred_in_history_viewport(&collapsed, &shell, &ctx, window, state);

        shell.handle_settings_event(&ctx, SettingsEvent::RightPane(true), panes_width);
        let shown = render_frame_shapes_in_window(window, &mut shell, &ctx, Vec::new());
        assert_message_centred_in_history_viewport(&shown, &shell, &ctx, window, state);

        // Drag the divider to the middle; the moved left pane stays centred
        // while both panes remain visible.
        let panes_left = window.left() + PANEL_MARGIN;
        let middle = panes_left + panes_width / 2.0;
        shell.handle_gesture(
            &ctx,
            PaneGesture::DragStart(Grip::Divider),
            panes_left,
            panes_width,
        );
        shell.handle_gesture(
            &ctx,
            PaneGesture::Drag(Grip::Divider, middle),
            panes_left,
            panes_width,
        );
        shell.handle_gesture(
            &ctx,
            PaneGesture::DragEnd(Grip::Divider),
            panes_left,
            panes_width,
        );
        assert_eq!(
            shell.settings().left_pane_percent,
            50,
            "{}: dragging the divider did not move it to the middle",
            state.label(),
        );
        let moved = render_frame_shapes_in_window(window, &mut shell, &ctx, Vec::new());
        assert_message_centred_in_history_viewport(&moved, &shell, &ctx, window, state);
    }
}

#[test]
fn neither_empty_state_paints_a_scrollbar_or_content_beyond_the_results_viewport() {
    let window = window_rect();
    for state in EmptyState::ALL {
        for (layout, settings) in [
            ("default layout", Settings::default()),
            (
                "details collapsed",
                Settings {
                    left_pane_percent: 100,
                    ..Settings::default()
                },
            ),
            (
                "divider moved",
                Settings {
                    left_pane_percent: 50,
                    ..Settings::default()
                },
            ),
        ] {
            let mut shell = shell_in_empty_state(state, settings);
            let ctx = frame_context();
            let frame = render_frame_shapes_in_window(window, &mut shell, &ctx, Vec::new());
            assert_history_paints_empty_state(&frame, &shell, Some(state.message()));
            let context = format!("{} / {layout}", state.label());
            assert_no_history_scrollbar(&frame, &shell, &ctx, window, &context);
            assert_no_history_content_beyond_results_viewport(
                &frame, &shell, &ctx, window, &context,
            );
        }
    }
}

/// A fresh shell past its first frame in `theme`, for divider pointer tests.
fn settled_pointer_shell(theme: Theme) -> (UiShell, eframe::egui::Context) {
    let mut shell = UiShell::new(SettingsKeeper::new(Settings::default(), None));
    settle_launch(&mut shell);
    let ctx = frame_context();
    ctx.set_theme(theme);
    (shell, ctx)
}

/// A fresh shell past its first frame in `theme`, with the Details pane
/// collapsed and one entry highlighted, for edge-handle pointer tests.
fn settled_collapsed_details_shell(theme: Theme) -> (UiShell, eframe::egui::Context) {
    let settings = Settings {
        left_pane_percent: rappel_core::HIDDEN_PERCENT,
        ..Settings::default()
    };
    let shell = shell_with_marked_entry_and_settings("alpha", settings);
    let ctx = frame_context();
    ctx.set_theme(theme);
    (shell, ctx)
}

/// The frame's one full-height vertical line segment. The divider is the only
/// long vertical line the normal screen paints.
fn painted_divider_line(frame: &PaintedFrame) -> &PaintedLineSegment {
    let lines: Vec<&PaintedLineSegment> = frame
        .lines
        .iter()
        .filter(|line| {
            let [start, end] = line.points;
            (start.x - end.x).abs() <= 0.01 && (start.y - end.y).abs() > 100.0
        })
        .collect();
    assert_eq!(
        lines.len(),
        1,
        "the frame paints {} full-height vertical lines, not one: {lines:?}",
        lines.len()
    );
    lines[0]
}

/// The frame's one 6 × 26 px divider handle centred on `split_x`.
fn painted_divider_handle(frame: &PaintedFrame, split_x: f32) -> &PaintedRect {
    let handles: Vec<&PaintedRect> = frame
        .rects
        .iter()
        .filter(|handle| {
            (handle.rect.width() - 6.0).abs() <= 0.01
                && (handle.rect.height() - 26.0).abs() <= 0.01
                && (handle.rect.center().x - split_x).abs() <= 0.01
        })
        .collect();
    assert_eq!(
        handles.len(),
        1,
        "the frame paints {} 6 × 26 divider handles centred on x={split_x}, not one: {handles:?}",
        handles.len()
    );
    handles[0]
}

/// Asserts the divider line is painted 1 px in the theme's neutral stroke from
/// the top to the bottom of the pane area, at `split_x`, and never Accent.
fn assert_divider_line_is_neutral(
    frame: &PaintedFrame,
    ctx: &eframe::egui::Context,
    theme: Theme,
    split_x: f32,
    context: &str,
) {
    let line = painted_divider_line(frame);
    let neutral = ctx
        .style_of(theme)
        .visuals
        .widgets
        .noninteractive
        .bg_stroke
        .color;
    let strip_gap = ctx.style_of(theme).spacing.item_spacing.y;
    let window = window_rect();
    let expected_top = window.top() + PANEL_MARGIN + FILTER_ROW_HEIGHT + strip_gap;
    let expected_bottom = window.bottom() - PANEL_MARGIN;
    let [start, end] = line.points;
    let [top, bottom] = if start.y <= end.y {
        [start, end]
    } else {
        [end, start]
    };
    assert!(
        (start.x - split_x).abs() <= 0.01 && (end.x - split_x).abs() <= 0.01,
        "{theme:?} / {context}: the divider line runs at x={}..{}, not the split x={split_x}",
        start.x,
        end.x
    );
    assert!(
        (top.y - expected_top).abs() <= 0.01 && (bottom.y - expected_bottom).abs() <= 0.01,
        "{theme:?} / {context}: the divider line spans y={}..{}, not the pane area {expected_top}..{expected_bottom}",
        top.y,
        bottom.y
    );
    assert_eq!(
        line.stroke_width, 1.0,
        "{theme:?} / {context}: the divider line is {} px wide, not 1 px",
        line.stroke_width
    );
    assert_eq!(
        line.stroke_color, neutral,
        "{theme:?} / {context}: the divider line is {:?}, not the neutral stroke {neutral:?}",
        line.stroke_color
    );
    assert_ne!(
        line.stroke_color, ACCENT,
        "{theme:?} / {context}: the divider line is painted in Accent"
    );
}

/// The frame's one 6 × 26 px collapsed-details edge handle, centred 3 px
/// inside the pane area's right edge.
fn painted_edge_handle(frame: &PaintedFrame, edge_x: f32) -> &PaintedRect {
    let handles: Vec<&PaintedRect> = frame
        .rects
        .iter()
        .filter(|handle| {
            (handle.rect.width() - 6.0).abs() <= 0.01
                && (handle.rect.height() - 26.0).abs() <= 0.01
                && (handle.rect.center().x - (edge_x - 3.0)).abs() <= 0.01
        })
        .collect();
    assert_eq!(
        handles.len(),
        1,
        "the frame paints {} 6 × 26 collapsed edge handles centred on x={}, not one: {handles:?}",
        handles.len(),
        edge_x - 3.0
    );
    handles[0]
}

/// Asserts the collapsed-details edge paints no full-height vertical line:
/// the edge strip is paint-free apart from its handle.
fn assert_no_edge_line(frame: &PaintedFrame, context: &str) {
    let lines: Vec<&PaintedLineSegment> = frame
        .lines
        .iter()
        .filter(|line| {
            let [start, end] = line.points;
            (start.x - end.x).abs() <= 0.01 && (start.y - end.y).abs() > 100.0
        })
        .collect();
    assert!(
        lines.is_empty(),
        "{context}: the collapsed-details edge painted {} full-height vertical lines: {lines:?}",
        lines.len()
    );
}

/// Both panes visible: the divider line stays the 1 px neutral stroke in every
/// state, hovering it away from the handle leaves both line and handle
/// neutral, and pressing, dragging or double-clicking the line is inert. Only
/// the 6 × 26 px handle is interactive: hovering fills it Accent with the line
/// neutral, moving between handle and line clears and restores the Accent,
/// dragging the handle tracks the pointer and keeps only the handle Accent
/// while the pointer is off it, releasing away returns the handle to neutral,
/// and double-clicking it still collapses the Details pane.
#[test]
fn the_divider_line_is_neutral_and_inert_while_only_its_handle_drives_hover_drag_and_collapse() {
    let window = window_rect();
    let panes_width = panes_width(window.width());
    let panes_left = window.left() + PANEL_MARGIN;

    // Both themes pin the neutral line and the handle's hover paint while the
    // pointer crosses between the line and the handle.
    for theme in [Theme::Dark, Theme::Light] {
        let (mut shell, ctx) = settled_pointer_shell(theme);
        let neutral = ctx
            .style_of(theme)
            .visuals
            .widgets
            .noninteractive
            .bg_stroke
            .color;
        let settled = render_frame_shapes_in_window(window, &mut shell, &ctx, Vec::new());
        let split_x = panes_split_x_in_window(&shell, window);
        assert_divider_line_is_neutral(&settled, &ctx, theme, split_x, "settled");
        let handle = painted_divider_handle(&settled, split_x);
        assert_eq!(
            handle.fill, neutral,
            "{theme:?}: the settled handle fill is {:?}, not the neutral stroke {neutral:?}",
            handle.fill
        );
        let handle_centre = handle.rect.center();
        let line_point = pos2(split_x, handle_centre.y - 60.0);

        let line_hovered =
            render_frame_shapes_in_window(window, &mut shell, &ctx, move_to(line_point));
        assert_divider_line_is_neutral(
            &line_hovered,
            &ctx,
            theme,
            split_x,
            "hovering the line away from the handle",
        );
        assert_eq!(
            line_hovered.cursor_icon,
            CursorIcon::Default,
            "{theme:?}: hovering the divider line emitted {:?}, not the arrow cursor",
            line_hovered.cursor_icon
        );
        let handle_fill = painted_divider_handle(&line_hovered, split_x).fill;
        assert_eq!(
            handle_fill, neutral,
            "{theme:?}: hovering the divider line away from the handle filled it {handle_fill:?}, not neutral {neutral:?}"
        );

        let handle_hovered =
            render_frame_shapes_in_window(window, &mut shell, &ctx, move_to(handle_centre));
        assert_divider_line_is_neutral(
            &handle_hovered,
            &ctx,
            theme,
            split_x,
            "hovering the handle",
        );
        assert_eq!(
            handle_hovered.cursor_icon,
            CursorIcon::ResizeHorizontal,
            "{theme:?}: hovering the divider handle emitted {:?}, not the horizontal resize cursor",
            handle_hovered.cursor_icon
        );
        assert_eq!(
            painted_divider_handle(&handle_hovered, split_x).fill,
            ACCENT,
            "{theme:?}: hovering the divider handle did not fill it Accent"
        );

        let left_handle =
            render_frame_shapes_in_window(window, &mut shell, &ctx, move_to(line_point));
        assert_divider_line_is_neutral(
            &left_handle,
            &ctx,
            theme,
            split_x,
            "moving from the handle to the line",
        );
        assert_eq!(
            painted_divider_handle(&left_handle, split_x).fill,
            neutral,
            "{theme:?}: moving from the handle to the line did not clear the handle's Accent"
        );

        let back_on_handle =
            render_frame_shapes_in_window(window, &mut shell, &ctx, move_to(handle_centre));
        assert_divider_line_is_neutral(
            &back_on_handle,
            &ctx,
            theme,
            split_x,
            "moving from the line to the handle",
        );
        assert_eq!(
            painted_divider_handle(&back_on_handle, split_x).fill,
            ACCENT,
            "{theme:?}: moving from the line to the handle did not fill the handle Accent"
        );
    }

    let theme = Theme::Dark;
    let neutral = {
        let (_, ctx) = settled_pointer_shell(theme);
        ctx.style_of(theme)
            .visuals
            .widgets
            .noninteractive
            .bg_stroke
            .color
    };

    // Pressing and dragging the line away from the handle starts no drag and
    // leaves the split and stored percentage unchanged.
    {
        let (mut shell, ctx) = settled_pointer_shell(theme);
        let settled = render_frame_shapes_in_window(window, &mut shell, &ctx, Vec::new());
        let split_x = panes_split_x_in_window(&shell, window);
        let handle = painted_divider_handle(&settled, split_x).rect;
        let line_point = pos2(split_x, handle.center().y - 60.0);
        let initial_percent = shell.settings().left_pane_percent;
        let drag_to = pos2(split_x + 120.0, line_point.y);

        render_frame_shapes_in_window(window, &mut shell, &ctx, press_at(line_point));
        render_frame_shapes_in_window(window, &mut shell, &ctx, move_to(drag_to));
        render_frame_shapes_in_window(window, &mut shell, &ctx, Vec::new());
        let released = render_frame_shapes_in_window(window, &mut shell, &ctx, release_at(drag_to));

        assert_eq!(
            shell.settings().left_pane_percent,
            initial_percent,
            "pressing and dragging the divider line away from the handle moved the split to {}%, not the unchanged {initial_percent}%",
            shell.settings().left_pane_percent
        );
        assert!(
            (panes_split_x_in_window(&shell, window) - split_x).abs() <= 0.01,
            "pressing and dragging the divider line away from the handle moved the split from {split_x}"
        );
        assert_divider_line_is_neutral(&released, &ctx, theme, split_x, "after line drag release");
        assert_eq!(
            painted_divider_handle(&released, split_x).fill,
            neutral,
            "pressing and dragging the divider line away from the handle filled the handle {:?}, not neutral {neutral:?}",
            painted_divider_handle(&released, split_x).fill
        );
    }

    // Double-clicking the line away from the handle does not collapse Details.
    {
        let (mut shell, ctx) = settled_pointer_shell(theme);
        let settled = render_frame_shapes_in_window(window, &mut shell, &ctx, Vec::new());
        let split_x = panes_split_x_in_window(&shell, window);
        let handle = painted_divider_handle(&settled, split_x).rect;
        let line_point = pos2(split_x, handle.center().y - 60.0);
        let initial_percent = shell.settings().left_pane_percent;

        render_frame_shapes_in_window(window, &mut shell, &ctx, click_at(line_point));
        render_frame_shapes_in_window(window, &mut shell, &ctx, click_at(line_point));

        assert_eq!(
            shell.settings().left_pane_percent,
            initial_percent,
            "double-clicking the divider line away from the handle collapsed the Details pane to {}%, not the unchanged {initial_percent}%",
            shell.settings().left_pane_percent
        );
        let after = render_frame_shapes_in_window(window, &mut shell, &ctx, Vec::new());
        assert_divider_line_is_neutral(&after, &ctx, theme, split_x, "after line double-click");
        assert_eq!(
            painted_divider_handle(&after, split_x).fill,
            neutral,
            "double-clicking the divider line away from the handle filled the handle {:?}, not neutral {neutral:?}",
            painted_divider_handle(&after, split_x).fill
        );
    }

    // Pressing and dragging the handle moves the split, keeps only the handle
    // Accent while the pointer moves off it, and clears the Accent on release
    // away from the handle.
    {
        let (mut shell, ctx) = settled_pointer_shell(theme);
        let settled = render_frame_shapes_in_window(window, &mut shell, &ctx, Vec::new());
        let split_x = panes_split_x_in_window(&shell, window);
        let handle = painted_divider_handle(&settled, split_x).rect;
        let target_x = panes_left + panes_width / 2.0;
        let drag_to = pos2(target_x, handle.center().y + 80.0);

        let pressed =
            render_frame_shapes_in_window(window, &mut shell, &ctx, press_at(handle.center()));
        assert_divider_line_is_neutral(&pressed, &ctx, theme, split_x, "pressing the handle");
        assert_eq!(
            painted_divider_handle(&pressed, split_x).fill,
            ACCENT,
            "pressing the divider handle did not fill it Accent"
        );

        render_frame_shapes_in_window(window, &mut shell, &ctx, move_to(drag_to));
        let active = render_frame_shapes_in_window(window, &mut shell, &ctx, Vec::new());
        assert_divider_line_is_neutral(&active, &ctx, theme, split_x, "starting the handle drag");
        assert_eq!(
            painted_divider_handle(&active, split_x).fill,
            ACCENT,
            "dragging the handle while the pointer is off it did not keep the handle Accent"
        );

        let tracked = render_frame_shapes_in_window(window, &mut shell, &ctx, Vec::new());
        assert_divider_line_is_neutral(
            &tracked,
            &ctx,
            theme,
            target_x,
            "dragging the handle to the middle",
        );
        assert_eq!(
            painted_divider_handle(&tracked, target_x).fill,
            ACCENT,
            "dragging the handle to the middle did not keep only the handle Accent"
        );

        let released = render_frame_shapes_in_window(window, &mut shell, &ctx, release_at(drag_to));
        assert_eq!(
            shell.settings().left_pane_percent,
            50,
            "releasing the handle drag at the middle did not store 50%, got {}%",
            shell.settings().left_pane_percent
        );
        assert_divider_line_is_neutral(
            &released,
            &ctx,
            theme,
            target_x,
            "releasing the handle drag",
        );

        let after_release = render_frame_shapes_in_window(window, &mut shell, &ctx, Vec::new());
        assert_divider_line_is_neutral(
            &after_release,
            &ctx,
            theme,
            target_x,
            "after releasing the handle away from it",
        );
        assert_eq!(
            painted_divider_handle(&after_release, target_x).fill,
            neutral,
            "releasing the handle drag away from the handle left it Accent instead of neutral {neutral:?}"
        );
    }

    // Double-clicking the handle still collapses the Details pane.
    {
        let (mut shell, ctx) = settled_pointer_shell(theme);
        let settled = render_frame_shapes_in_window(window, &mut shell, &ctx, Vec::new());
        let split_x = panes_split_x_in_window(&shell, window);
        let handle_centre = painted_divider_handle(&settled, split_x).rect.center();

        render_frame_shapes_in_window(window, &mut shell, &ctx, click_at(handle_centre));
        render_frame_shapes_in_window(window, &mut shell, &ctx, click_at(handle_centre));

        assert_eq!(
            shell.settings().left_pane_percent,
            100,
            "double-clicking the divider handle did not collapse the Details pane to 100%, got {}%",
            shell.settings().left_pane_percent
        );
    }
}

/// Details collapsed: the edge strip paints no line and stays inert away from
/// the 6 × 26 px edge handle. In both themes the handle is neutral at rest,
/// hovering the strip leaves it neutral, hovering the handle fills it Accent,
/// and moving between strip and handle clears and restores the Accent. Pressing
/// or double-clicking the strip away from the handle starts no drag and does
/// not restore Details, while dragging the handle keeps the drag tracking and
/// only the handle Accent when the pointer leaves it, stores the dragged
/// percentage on release, and returns the handle to neutral; double-clicking
/// the handle still restores Details.
#[test]
fn the_collapsed_details_edge_strip_is_inert_while_only_its_handle_drives_hover_drag_and_restore() {
    let window = window_rect();
    let panes_width = panes_width(window.width());
    let panes_left = window.left() + PANEL_MARGIN;
    let edge_x = window.right() - PANEL_MARGIN;

    // Both themes pin the handle's hover paint while the pointer crosses
    // between the inert edge strip and the handle.
    for theme in [Theme::Dark, Theme::Light] {
        let (mut shell, ctx) = settled_collapsed_details_shell(theme);
        let neutral = ctx
            .style_of(theme)
            .visuals
            .widgets
            .noninteractive
            .bg_stroke
            .color;
        let settled = render_frame_shapes_in_window(window, &mut shell, &ctx, Vec::new());
        assert_no_edge_line(&settled, "settled collapsed Details");
        let strip_gap = ctx.style_of(theme).spacing.item_spacing.y;
        let expected_top = window.top() + PANEL_MARGIN + FILTER_ROW_HEIGHT + strip_gap;
        let expected_bottom = window.bottom() - PANEL_MARGIN;
        let expected_center_y = (expected_top + expected_bottom) / 2.0;
        let handle = painted_edge_handle(&settled, edge_x);
        assert_eq!(
            handle.fill, neutral,
            "{theme:?}: the settled collapsed edge handle fill is {:?}, not the neutral stroke {neutral:?}",
            handle.fill
        );
        assert!(
            (handle.rect.right() - edge_x).abs() <= 0.01,
            "{theme:?}: the collapsed edge handle sits at x={}..={}, not hugging the pane area's right edge {edge_x}",
            handle.rect.left(),
            handle.rect.right()
        );
        assert!(
            (handle.rect.center().y - expected_center_y).abs() <= 0.01,
            "{theme:?}: the collapsed edge handle is centred on y={}, not the pane area's centre {expected_center_y}",
            handle.rect.center().y
        );
        let handle_centre = handle.rect.center();
        let strip_point = pos2(edge_x - 3.0, handle_centre.y - 60.0);

        let strip_hovered =
            render_frame_shapes_in_window(window, &mut shell, &ctx, move_to(strip_point));
        assert_no_edge_line(
            &strip_hovered,
            "hovering the edge strip away from the handle",
        );
        assert_eq!(
            strip_hovered.cursor_icon,
            CursorIcon::Default,
            "{theme:?}: hovering the collapsed edge strip emitted {:?}, not the arrow cursor",
            strip_hovered.cursor_icon
        );
        let handle_fill = painted_edge_handle(&strip_hovered, edge_x).fill;
        assert_eq!(
            handle_fill, neutral,
            "{theme:?}: hovering the collapsed edge strip away from the handle filled it {handle_fill:?}, not neutral {neutral:?}"
        );

        let handle_hovered =
            render_frame_shapes_in_window(window, &mut shell, &ctx, move_to(handle_centre));
        assert_no_edge_line(&handle_hovered, "hovering the collapsed edge handle");
        assert_eq!(
            handle_hovered.cursor_icon,
            CursorIcon::ResizeHorizontal,
            "{theme:?}: hovering the collapsed edge handle emitted {:?}, not the horizontal resize cursor",
            handle_hovered.cursor_icon
        );
        assert_eq!(
            painted_edge_handle(&handle_hovered, edge_x).fill,
            ACCENT,
            "{theme:?}: hovering the collapsed edge handle did not fill it Accent"
        );

        let left_handle =
            render_frame_shapes_in_window(window, &mut shell, &ctx, move_to(strip_point));
        assert_no_edge_line(&left_handle, "moving from the edge handle to the strip");
        assert_eq!(
            painted_edge_handle(&left_handle, edge_x).fill,
            neutral,
            "{theme:?}: moving from the collapsed edge handle to the strip did not clear the handle's Accent"
        );

        let back_on_handle =
            render_frame_shapes_in_window(window, &mut shell, &ctx, move_to(handle_centre));
        assert_no_edge_line(&back_on_handle, "moving from the edge strip to the handle");
        assert_eq!(
            painted_edge_handle(&back_on_handle, edge_x).fill,
            ACCENT,
            "{theme:?}: moving from the collapsed edge strip to the handle did not fill the handle Accent"
        );
    }

    let theme = Theme::Dark;
    let neutral = {
        let (_, ctx) = settled_collapsed_details_shell(theme);
        ctx.style_of(theme)
            .visuals
            .widgets
            .noninteractive
            .bg_stroke
            .color
    };

    // Pressing and dragging the edge strip away from the handle starts no
    // drag and leaves the split and stored percentage unchanged.
    {
        let (mut shell, ctx) = settled_collapsed_details_shell(theme);
        let settled = render_frame_shapes_in_window(window, &mut shell, &ctx, Vec::new());
        let handle = painted_edge_handle(&settled, edge_x).rect;
        let strip_point = pos2(edge_x - 3.0, handle.center().y - 60.0);
        let initial_percent = shell.settings().left_pane_percent;
        let initial_split_x = panes_split_x_in_window(&shell, window);
        let drag_to = pos2(panes_left + panes_width / 2.0, strip_point.y);

        let pressed =
            render_frame_shapes_in_window(window, &mut shell, &ctx, press_at(strip_point));
        assert_no_edge_line(
            &pressed,
            "pressing the collapsed edge strip away from the handle",
        );
        assert_eq!(
            painted_edge_handle(&pressed, edge_x).fill,
            neutral,
            "pressing the collapsed edge strip away from the handle filled the handle {:?}, not neutral {neutral:?}",
            painted_edge_handle(&pressed, edge_x).fill
        );
        render_frame_shapes_in_window(window, &mut shell, &ctx, move_to(drag_to));
        render_frame_shapes_in_window(window, &mut shell, &ctx, Vec::new());
        let released = render_frame_shapes_in_window(window, &mut shell, &ctx, release_at(drag_to));

        assert_eq!(
            shell.settings().left_pane_percent,
            initial_percent,
            "pressing and dragging the collapsed edge strip away from the handle moved the split to {}%, not the unchanged {initial_percent}%",
            shell.settings().left_pane_percent
        );
        assert!(
            (panes_split_x_in_window(&shell, window) - initial_split_x).abs() <= 0.01,
            "pressing and dragging the collapsed edge strip away from the handle moved the split from {initial_split_x}"
        );
        assert_no_edge_line(&released, "after collapsed edge strip drag release");
        assert_eq!(
            painted_edge_handle(&released, edge_x).fill,
            neutral,
            "pressing and dragging the collapsed edge strip away from the handle filled the handle {:?}, not neutral {neutral:?}",
            painted_edge_handle(&released, edge_x).fill
        );
    }

    // Double-clicking the edge strip away from the handle does not restore
    // Details.
    {
        let (mut shell, ctx) = settled_collapsed_details_shell(theme);
        let settled = render_frame_shapes_in_window(window, &mut shell, &ctx, Vec::new());
        let handle = painted_edge_handle(&settled, edge_x).rect;
        let strip_point = pos2(edge_x - 3.0, handle.center().y - 60.0);
        let initial_percent = shell.settings().left_pane_percent;

        render_frame_shapes_in_window(window, &mut shell, &ctx, click_at(strip_point));
        render_frame_shapes_in_window(window, &mut shell, &ctx, click_at(strip_point));

        assert_eq!(
            shell.settings().left_pane_percent,
            initial_percent,
            "double-clicking the collapsed edge strip away from the handle restored the Details pane to {}%, not the unchanged {initial_percent}%",
            shell.settings().left_pane_percent
        );
        let after = render_frame_shapes_in_window(window, &mut shell, &ctx, Vec::new());
        assert_no_edge_line(&after, "after collapsed edge strip double-click");
        assert_eq!(
            painted_edge_handle(&after, edge_x).fill,
            neutral,
            "double-clicking the collapsed edge strip away from the handle filled the handle {:?}, not neutral {neutral:?}",
            painted_edge_handle(&after, edge_x).fill
        );
    }

    // Pressing and dragging the edge handle restores and resizes the panes,
    // keeps tracking and the handle Accent while the pointer moves off it,
    // stores the dragged percentage on release, and clears the Accent on
    // release away from the handle.
    {
        let (mut shell, ctx) = settled_collapsed_details_shell(theme);
        let settled = render_frame_shapes_in_window(window, &mut shell, &ctx, Vec::new());
        let handle = painted_edge_handle(&settled, edge_x).rect;
        let target_x = panes_left + panes_width / 2.0;
        let drag_to = pos2(target_x, handle.center().y + 80.0);

        let pressed =
            render_frame_shapes_in_window(window, &mut shell, &ctx, press_at(handle.center()));
        assert_no_edge_line(&pressed, "pressing the collapsed edge handle");
        assert_eq!(
            painted_edge_handle(&pressed, edge_x).fill,
            ACCENT,
            "pressing the collapsed edge handle did not fill it Accent"
        );

        let active = render_frame_shapes_in_window(window, &mut shell, &ctx, move_to(drag_to));
        assert_no_edge_line(&active, "starting the collapsed edge handle drag");
        assert_eq!(
            painted_edge_handle(&active, edge_x).fill,
            ACCENT,
            "dragging the collapsed edge handle while the pointer is off it did not keep the handle Accent"
        );

        // The move frame starts the drag; the next frame applies the dragged
        // split, which the following frame paints at its new position.
        render_frame_shapes_in_window(window, &mut shell, &ctx, Vec::new());
        let tracked = render_frame_shapes_in_window(window, &mut shell, &ctx, Vec::new());
        assert_divider_line_is_neutral(
            &tracked,
            &ctx,
            theme,
            target_x,
            "dragging the collapsed edge handle to the middle",
        );
        assert_eq!(
            painted_divider_handle(&tracked, target_x).fill,
            ACCENT,
            "dragging the collapsed edge handle to the middle did not keep only the handle Accent"
        );

        let released = render_frame_shapes_in_window(window, &mut shell, &ctx, release_at(drag_to));
        assert_eq!(
            shell.settings().left_pane_percent,
            50,
            "releasing the collapsed edge handle drag at the middle did not store 50%, got {}%",
            shell.settings().left_pane_percent
        );
        assert_divider_line_is_neutral(
            &released,
            &ctx,
            theme,
            target_x,
            "releasing the collapsed edge handle drag",
        );

        let after_release = render_frame_shapes_in_window(window, &mut shell, &ctx, Vec::new());
        assert_divider_line_is_neutral(
            &after_release,
            &ctx,
            theme,
            target_x,
            "after releasing the collapsed edge handle away from it",
        );
        assert_eq!(
            painted_divider_handle(&after_release, target_x).fill,
            neutral,
            "releasing the collapsed edge handle drag away from the handle left it Accent instead of neutral {neutral:?}"
        );
    }

    // Double-clicking the edge handle still restores the Details pane.
    {
        let (mut shell, ctx) = settled_collapsed_details_shell(theme);
        let settled = render_frame_shapes_in_window(window, &mut shell, &ctx, Vec::new());
        let handle_centre = painted_edge_handle(&settled, edge_x).rect.center();

        render_frame_shapes_in_window(window, &mut shell, &ctx, click_at(handle_centre));
        render_frame_shapes_in_window(window, &mut shell, &ctx, click_at(handle_centre));

        assert_eq!(
            shell.settings().left_pane_percent,
            35,
            "double-clicking the collapsed edge handle did not restore the Details pane to 35%, got {}%",
            shell.settings().left_pane_percent
        );
        let restored = render_frame_shapes_in_window(window, &mut shell, &ctx, Vec::new());
        let split_x = panes_split_x_in_window(&shell, window);
        assert_divider_line_is_neutral(
            &restored,
            &ctx,
            theme,
            split_x,
            "after restoring the Details pane from the collapsed edge handle",
        );
    }
}

/// The divider handle shows the horizontal-resize cursor when hovered,
/// pressed, held, double-clicked or released over, and while a drag is active,
/// including with the pointer off the handle and after the drag moved it;
/// releasing away and the next settled frame stay default.
#[test]
fn the_divider_handle_cursor_is_horizontal_resize_when_hovered_pressed_or_released_over_it_and_while_dragging()
 {
    let window = window_rect();
    let panes_width = panes_width(window.width());
    let panes_left = window.left() + PANEL_MARGIN;

    for theme in [Theme::Dark, Theme::Light] {
        let (mut shell, ctx) = settled_pointer_shell(theme);
        let settled = render_frame_shapes_in_window(window, &mut shell, &ctx, Vec::new());
        assert_eq!(
            settled.cursor_icon,
            CursorIcon::Default,
            "{theme:?}: the settled divider frame emitted {:?}, not the arrow cursor",
            settled.cursor_icon
        );
        let split_x = panes_split_x_in_window(&shell, window);
        let handle_centre = painted_divider_handle(&settled, split_x).rect.center();
        let target_x = panes_left + panes_width / 2.0;
        let drag_to = pos2(target_x, handle_centre.y + 80.0);

        let hovered =
            render_frame_shapes_in_window(window, &mut shell, &ctx, move_to(handle_centre));
        assert_eq!(
            hovered.cursor_icon,
            CursorIcon::ResizeHorizontal,
            "{theme:?}: hovering the divider handle emitted {:?}, not the horizontal-resize cursor",
            hovered.cursor_icon
        );

        let pressed =
            render_frame_shapes_in_window(window, &mut shell, &ctx, press_at(handle_centre));
        assert_eq!(
            pressed.cursor_icon,
            CursorIcon::ResizeHorizontal,
            "{theme:?}: pressing the divider handle emitted {:?}, not the horizontal-resize cursor",
            pressed.cursor_icon
        );

        let held = render_frame_shapes_in_window(window, &mut shell, &ctx, Vec::new());
        assert_eq!(
            held.cursor_icon,
            CursorIcon::ResizeHorizontal,
            "{theme:?}: holding the pressed divider handle emitted {:?}, not the horizontal-resize cursor",
            held.cursor_icon
        );

        render_frame_shapes_in_window(window, &mut shell, &ctx, move_to(drag_to));
        let dragged = render_frame_shapes_in_window(window, &mut shell, &ctx, Vec::new());
        let dragged_handle = painted_divider_handle(&dragged, split_x).rect;
        assert!(
            !dragged_handle.contains(drag_to),
            "{theme:?}: the drag target {drag_to:?} is still on the divider handle {dragged_handle:?}"
        );
        assert_eq!(
            dragged.cursor_icon,
            CursorIcon::ResizeHorizontal,
            "{theme:?}: dragging the divider handle off it emitted {:?}, not the horizontal-resize cursor",
            dragged.cursor_icon
        );

        let released = render_frame_shapes_in_window(window, &mut shell, &ctx, release_at(drag_to));
        assert_eq!(
            released.cursor_icon,
            CursorIcon::Default,
            "{theme:?}: releasing the divider drag away from the handle emitted {:?}, not the arrow cursor",
            released.cursor_icon
        );
        let after_release = render_frame_shapes_in_window(window, &mut shell, &ctx, Vec::new());
        assert_eq!(
            after_release.cursor_icon,
            CursorIcon::Default,
            "{theme:?}: the frame after releasing the divider drag away emitted {:?}, not the arrow cursor",
            after_release.cursor_icon
        );

        // Releasing with the pointer back over the handle the drag moved emits
        // the horizontal-resize cursor.
        let (mut shell, ctx) = settled_pointer_shell(theme);
        let settled = render_frame_shapes_in_window(window, &mut shell, &ctx, Vec::new());
        let split_x = panes_split_x_in_window(&shell, window);
        let handle_centre = painted_divider_handle(&settled, split_x).rect.center();
        let drag_to = pos2(target_x, handle_centre.y + 80.0);

        render_frame_shapes_in_window(window, &mut shell, &ctx, press_at(handle_centre));
        render_frame_shapes_in_window(window, &mut shell, &ctx, move_to(drag_to));
        render_frame_shapes_in_window(window, &mut shell, &ctx, Vec::new());
        let tracked = render_frame_shapes_in_window(window, &mut shell, &ctx, Vec::new());
        let current_centre = painted_divider_handle(&tracked, target_x).rect.center();
        render_frame_shapes_in_window(window, &mut shell, &ctx, move_to(current_centre));
        let released =
            render_frame_shapes_in_window(window, &mut shell, &ctx, release_at(current_centre));
        assert_eq!(
            released.cursor_icon,
            CursorIcon::ResizeHorizontal,
            "{theme:?}: releasing the divider drag over the handle emitted {:?}, not the horizontal-resize cursor",
            released.cursor_icon
        );

        // Double-clicking the handle emits the horizontal-resize cursor while
        // still collapsing the Details pane.
        let (mut shell, ctx) = settled_pointer_shell(theme);
        let settled = render_frame_shapes_in_window(window, &mut shell, &ctx, Vec::new());
        let split_x = panes_split_x_in_window(&shell, window);
        let handle_centre = painted_divider_handle(&settled, split_x).rect.center();

        render_frame_shapes_in_window(window, &mut shell, &ctx, click_at(handle_centre));
        let double_clicked =
            render_frame_shapes_in_window(window, &mut shell, &ctx, click_at(handle_centre));
        assert_eq!(
            double_clicked.cursor_icon,
            CursorIcon::ResizeHorizontal,
            "{theme:?}: double-clicking the divider handle emitted {:?}, not the horizontal-resize cursor",
            double_clicked.cursor_icon
        );
        assert_eq!(
            shell.settings().left_pane_percent,
            100,
            "{theme:?}: double-clicking the divider handle did not collapse the Details pane to 100%, got {}%",
            shell.settings().left_pane_percent
        );
    }
}

/// The collapsed edge handle shows the horizontal-resize cursor when hovered,
/// pressed, held, double-clicked or released over, and while an active drag
/// leaves it and across the mid-drag restore switch to the divider handle
/// painted under the edge handle's widget id; releasing away and the next
/// settled frame emit the default arrow, and releasing over the restored
/// divider handle emits the horizontal-resize cursor.
#[test]
fn the_collapsed_edge_handle_cursor_is_horizontal_resize_when_hovered_pressed_or_released_over_it_and_while_dragging_across_restore()
 {
    let window = window_rect();
    let panes_width = panes_width(window.width());
    let panes_left = window.left() + PANEL_MARGIN;
    let edge_x = window.right() - PANEL_MARGIN;

    for theme in [Theme::Dark, Theme::Light] {
        let (mut shell, ctx) = settled_collapsed_details_shell(theme);
        let settled = render_frame_shapes_in_window(window, &mut shell, &ctx, Vec::new());
        assert_eq!(
            settled.cursor_icon,
            CursorIcon::Default,
            "{theme:?}: the settled collapsed edge frame emitted {:?}, not the arrow cursor",
            settled.cursor_icon
        );
        let edge_handle_centre = painted_edge_handle(&settled, edge_x).rect.center();
        let target_x = panes_left + panes_width / 2.0;
        let drag_to = pos2(target_x, edge_handle_centre.y + 80.0);

        let hovered =
            render_frame_shapes_in_window(window, &mut shell, &ctx, move_to(edge_handle_centre));
        assert_eq!(
            hovered.cursor_icon,
            CursorIcon::ResizeHorizontal,
            "{theme:?}: hovering the collapsed edge handle emitted {:?}, not the horizontal-resize cursor",
            hovered.cursor_icon
        );

        let pressed =
            render_frame_shapes_in_window(window, &mut shell, &ctx, press_at(edge_handle_centre));
        assert_eq!(
            pressed.cursor_icon,
            CursorIcon::ResizeHorizontal,
            "{theme:?}: pressing the collapsed edge handle emitted {:?}, not the horizontal-resize cursor",
            pressed.cursor_icon
        );

        let held = render_frame_shapes_in_window(window, &mut shell, &ctx, Vec::new());
        assert_eq!(
            held.cursor_icon,
            CursorIcon::ResizeHorizontal,
            "{theme:?}: holding the pressed collapsed edge handle emitted {:?}, not the horizontal-resize cursor",
            held.cursor_icon
        );

        render_frame_shapes_in_window(window, &mut shell, &ctx, move_to(drag_to));
        let dragged = render_frame_shapes_in_window(window, &mut shell, &ctx, Vec::new());
        let edge_handle = painted_edge_handle(&dragged, edge_x).rect;
        assert!(
            !edge_handle.contains(drag_to),
            "{theme:?}: the drag target {drag_to:?} is still on the collapsed edge handle {edge_handle:?}"
        );
        assert_eq!(
            dragged.cursor_icon,
            CursorIcon::ResizeHorizontal,
            "{theme:?}: dragging the collapsed edge handle off it emitted {:?}, not the horizontal-resize cursor",
            dragged.cursor_icon
        );

        // The next frame restores the Details pane mid-drag and paints the
        // divider handle under the edge handle's widget id; the drag keeps the
        // horizontal-resize cursor.
        let restored = render_frame_shapes_in_window(window, &mut shell, &ctx, Vec::new());
        let _ = painted_divider_handle(&restored, target_x);
        assert_eq!(
            restored.cursor_icon,
            CursorIcon::ResizeHorizontal,
            "{theme:?}: the mid-drag restore switch emitted {:?}, not the horizontal-resize cursor",
            restored.cursor_icon
        );

        let released = render_frame_shapes_in_window(window, &mut shell, &ctx, release_at(drag_to));
        assert_eq!(
            released.cursor_icon,
            CursorIcon::Default,
            "{theme:?}: releasing the collapsed edge drag away from the handle emitted {:?}, not the arrow cursor",
            released.cursor_icon
        );
        assert_eq!(
            shell.settings().left_pane_percent,
            50,
            "{theme:?}: releasing the collapsed edge drag at the middle did not store 50%, got {}%",
            shell.settings().left_pane_percent
        );
        let after_release = render_frame_shapes_in_window(window, &mut shell, &ctx, Vec::new());
        assert_eq!(
            after_release.cursor_icon,
            CursorIcon::Default,
            "{theme:?}: the frame after releasing the collapsed edge drag away emitted {:?}, not the arrow cursor",
            after_release.cursor_icon
        );

        // Releasing with the pointer back over the restored divider handle
        // painted for the edge drag emits the horizontal-resize cursor.
        let (mut shell, ctx) = settled_collapsed_details_shell(theme);
        let settled = render_frame_shapes_in_window(window, &mut shell, &ctx, Vec::new());
        let edge_handle_centre = painted_edge_handle(&settled, edge_x).rect.center();
        let drag_to = pos2(target_x, edge_handle_centre.y + 80.0);

        render_frame_shapes_in_window(window, &mut shell, &ctx, press_at(edge_handle_centre));
        render_frame_shapes_in_window(window, &mut shell, &ctx, move_to(drag_to));
        render_frame_shapes_in_window(window, &mut shell, &ctx, Vec::new());
        let restored = render_frame_shapes_in_window(window, &mut shell, &ctx, Vec::new());
        let current_centre = painted_divider_handle(&restored, target_x).rect.center();
        render_frame_shapes_in_window(window, &mut shell, &ctx, move_to(current_centre));
        let released =
            render_frame_shapes_in_window(window, &mut shell, &ctx, release_at(current_centre));
        assert_eq!(
            released.cursor_icon,
            CursorIcon::ResizeHorizontal,
            "{theme:?}: releasing the collapsed edge drag over the restored divider handle emitted {:?}, not the horizontal-resize cursor",
            released.cursor_icon
        );

        // Double-clicking the edge handle emits the horizontal-resize cursor
        // while still restoring the Details pane.
        let (mut shell, ctx) = settled_collapsed_details_shell(theme);
        let settled = render_frame_shapes_in_window(window, &mut shell, &ctx, Vec::new());
        let edge_handle_centre = painted_edge_handle(&settled, edge_x).rect.center();

        render_frame_shapes_in_window(window, &mut shell, &ctx, click_at(edge_handle_centre));
        let double_clicked =
            render_frame_shapes_in_window(window, &mut shell, &ctx, click_at(edge_handle_centre));
        assert_eq!(
            double_clicked.cursor_icon,
            CursorIcon::ResizeHorizontal,
            "{theme:?}: double-clicking the collapsed edge handle emitted {:?}, not the horizontal-resize cursor",
            double_clicked.cursor_icon
        );
        assert_eq!(
            shell.settings().left_pane_percent,
            35,
            "{theme:?}: double-clicking the collapsed edge handle did not restore the Details pane to 35%, got {}%",
            shell.settings().left_pane_percent
        );
    }
}

/// Guards the no-scrollbar helper against being vacuous: a populated History
/// tall enough to overflow paints a scrollbar rect in the same reserved band.
#[test]
fn a_populated_overflowing_history_paints_a_scrollbar_in_the_reserved_band() {
    let mut shell = UiShell::new(SettingsKeeper::new(Settings::default(), None));
    settle_launch(&mut shell);
    for index in 0..100u64 {
        shell.picker.capture(Capture::new(
            format!("entry {index:03}"),
            RecencyTime::new(Duration::from_secs(index + 1)),
        ));
    }
    const SCROLLBAR_SETTLE_FRAMES: usize = 60;
    let ctx = frame_context();
    let mut frame = PaintedFrame::default();
    // A floating scroll bar fades in over several frames.
    for _ in 0..SCROLLBAR_SETTLE_FRAMES {
        frame = render_frame_shapes(&mut shell, &ctx, Vec::new());
    }
    let scrollbars = history_scrollbar_rects(&frame, &shell, &ctx, window_rect());
    assert!(
        !scrollbars.is_empty(),
        "a populated overflowing History painted no scrollbar rect in the reserved band"
    );
}

#[test]
fn neither_empty_state_reports_a_row_measure() {
    for state in EmptyState::ALL {
        let mut shell = shell_in_empty_state(state, Settings::default());
        let ctx = frame_context();
        let frame = render_frame_shapes(&mut shell, &ctx, Vec::new());
        assert_history_paints_empty_state(&frame, &shell, Some(state.message()));
        assert!(
            shell.row_measure.is_none(),
            "{}: an empty-state frame reported a row measure {:?}",
            state.label(),
            shell.row_measure,
        );
    }
}

#[test]
fn a_no_match_keeps_the_cached_row_measure() {
    let mut shell = shell_with_marked_entry("alpha");
    let ctx = frame_context();
    render_frame_shapes(&mut shell, &ctx, Vec::new());
    let measure = shell
        .row_measure
        .expect("a non-empty History measured its rows");

    shell.query = NO_MATCH_QUERY.to_owned();
    shell.picker.set_query(NO_MATCH_QUERY);
    let frame = render_frame_shapes(&mut shell, &ctx, Vec::new());

    assert_eq!(
        shell.row_measure,
        Some(measure),
        "a no-match History replaced the cached row measure"
    );
    assert_history_paints_empty_state(&frame, &shell, Some(NO_MATCHES));
}

#[test]
fn neither_empty_state_message_is_selectable_or_copyable() {
    for state in EmptyState::ALL {
        let mut shell = shell_in_empty_state(state, Settings::default());
        let ctx = frame_context();
        let settled = render_frame_shapes(&mut shell, &ctx, Vec::new());
        assert_history_paints_empty_state(&settled, &shell, Some(state.message()));
        let message = find_history_text(&settled.texts, &shell, state.message()).clone();
        let press = pos2(message.left + 1.0, message.centre.y);
        let drag_to = pos2(message.left + message.width - 1.0, message.centre.y);

        let pressed = render_frame_shapes(&mut shell, &ctx, press_at(press));
        assert_no_history_selection_highlight(&pressed, &shell);
        let dragged = render_frame_shapes(&mut shell, &ctx, vec![Event::PointerMoved(drag_to)]);
        assert_no_history_selection_highlight(&dragged, &shell);
        let released = render_frame_shapes(&mut shell, &ctx, release_at(drag_to));
        assert_no_history_selection_highlight(&released, &shell);
        assert!(
            !find_history_text(&released.texts, &shell, state.message()).selection_highlight,
            "{}: {state_message:?} carries a selection highlight after a drag",
            state.label(),
            state_message = state.message(),
        );

        let copied = copied_texts(&mut shell, &ctx, vec![Event::Copy]);
        assert!(
            copied.is_empty(),
            "{}: dragging across {:?} issued copies: {copied:?}",
            state.label(),
            state.message(),
        );
    }
}

/// The picker and query state an empty-state click must leave alone.
struct EmptyStateBaseline {
    highlight: Option<usize>,
    query: String,
    result_count: usize,
}

impl EmptyStateBaseline {
    fn of(shell: &UiShell) -> Self {
        Self {
            highlight: shell.picker.highlight(),
            query: shell.query.clone(),
            result_count: shell.picker.result_count(),
        }
    }
}

/// A click on an empty-state message leaves its paint, selection, highlight,
/// query, result count, pending actions and window state untouched.
fn assert_empty_state_click_is_inert(
    shell: &mut UiShell,
    ctx: &eframe::egui::Context,
    state: EmptyState,
    initial: &PaintedText,
    action: &str,
    baseline: &EmptyStateBaseline,
) {
    let frame = render_frame_shapes(shell, ctx, click_at(initial.centre));
    assert_eq!(
        frame.cursor_icon,
        CursorIcon::Default,
        "{}: {action} {:?} emitted {:?}",
        state.label(),
        state.message(),
        frame.cursor_icon,
    );
    assert_same_painted_message(
        initial,
        find_history_text(&frame.texts, shell, state.message()),
        &format!("{} {action}", state.label()),
    );
    assert_no_history_selection_highlight(&frame, shell);
    assert_eq!(
        shell.picker.highlight(),
        baseline.highlight,
        "{}: {action} {:?} changed the highlight",
        state.label(),
        state.message(),
    );
    assert_eq!(
        shell.query,
        baseline.query,
        "{}: {action} {:?} changed the query",
        state.label(),
        state.message(),
    );
    assert_eq!(
        shell.picker.result_count(),
        baseline.result_count,
        "{}: {action} {:?} changed the result count",
        state.label(),
        state.message(),
    );
    assert!(
        shell.pending_selection.is_none(),
        "{}: {action} {:?} staged a selection",
        state.label(),
        state.message(),
    );
    assert!(
        shell.take_pending_write().is_none(),
        "{}: {action} {:?} staged a write",
        state.label(),
        state.message(),
    );
    assert!(
        shell.take_pending_visibility().is_none(),
        "{}: {action} {:?} staged a visibility change",
        state.label(),
        state.message(),
    );
    assert!(
        !shell.is_hidden(),
        "{}: {action} {:?} hid the window",
        state.label(),
        state.message(),
    );
}

#[test]
fn neither_empty_state_message_shows_a_hover_or_click_affordance_and_never_selects_an_entry() {
    for state in EmptyState::ALL {
        let mut shell = shell_in_empty_state(state, Settings::default());
        let ctx = frame_context();
        let settled = render_frame_shapes(&mut shell, &ctx, Vec::new());
        assert_history_paints_empty_state(&settled, &shell, Some(state.message()));
        let initial = find_history_text(&settled.texts, &shell, state.message()).clone();
        let bounds = painted_text_bounds(&initial);
        let settled_rects = rect_signatures(&rects_intersecting(&settled, bounds));

        let hovered = render_frame_shapes(&mut shell, &ctx, move_to(initial.centre));
        assert_eq!(
            hovered.cursor_icon,
            CursorIcon::Default,
            "{}: hovering {:?} emitted {:?}",
            state.label(),
            state.message(),
            hovered.cursor_icon,
        );
        let hovered_message = find_history_text(&hovered.texts, &shell, state.message());
        assert_same_painted_message(
            &initial,
            hovered_message,
            &format!("{} hovered", state.label()),
        );
        assert_eq!(
            rect_signatures(&rects_intersecting(&hovered, bounds)),
            settled_rects,
            "{}: hovering {:?} changed the painted rects over it",
            state.label(),
            state.message(),
        );

        let baseline = EmptyStateBaseline::of(&shell);

        // A click, then a second click within the double-click delay: neither
        // emits an Entry click or double-click, changes the query, or stages
        // a Selection or Restore.
        for action in ["clicking", "double-clicking"] {
            assert_empty_state_click_is_inert(&mut shell, &ctx, state, &initial, action, &baseline);
        }
    }
}

#[test]
fn a_click_on_either_empty_state_message_returns_focus_to_the_filter_field() {
    for state in EmptyState::ALL {
        let mut shell = shell_in_empty_state(state, Settings::default());
        let ctx = frame_context();
        shell.keyboard.handle(
            rappel_core::Key::Tab,
            rappel_core::Modifiers::default(),
            rappel_core::KeyContext {
                has_highlight: true,
            },
        );
        assert_eq!(
            shell.keyboard.focus(),
            Focus::Gear,
            "{}: Tab did not move core focus to the Gear",
            state.label(),
        );

        let settled = render_frame_with_logic(&mut shell, &ctx, Vec::new());
        let message_centre = find_history_text(&settled, &shell, state.message()).centre;
        assert!(
            !ctx.memory(|memory| memory.has_focus(shell.filter_id)),
            "{}: the Filter field already had egui focus before clicking the message",
            state.label(),
        );

        render_frame_with_logic(&mut shell, &ctx, click_at(message_centre));
        render_frame_with_logic(&mut shell, &ctx, Vec::new());

        assert_eq!(
            shell.keyboard.focus(),
            Focus::Filter,
            "{}: clicking {:?} did not return core focus to the Filter",
            state.label(),
            state.message(),
        );
        assert!(
            ctx.memory(|memory| memory.has_focus(shell.filter_id)),
            "{}: clicking {:?} did not give egui focus to the Filter field",
            state.label(),
            state.message(),
        );
    }
}

#[test]
fn neither_empty_state_answers_navigation_or_selection_keys() {
    let keys = [
        eframe::egui::Key::ArrowDown,
        eframe::egui::Key::PageDown,
        eframe::egui::Key::Enter,
    ];
    for state in EmptyState::ALL {
        let mut shell = shell_in_empty_state(state, Settings::default());
        let ctx = frame_context();
        let before_query = shell.query.clone();
        let before_count = shell.picker.result_count();
        render_frame_with_logic(&mut shell, &ctx, Vec::new());

        for key in keys {
            render_frame_with_logic(
                &mut shell,
                &ctx,
                vec![Event::Key {
                    key,
                    physical_key: None,
                    pressed: true,
                    repeat: false,
                    modifiers: Modifiers::NONE,
                }],
            );
            let context = format!("{}: {key:?}", state.label());
            assert_eq!(
                shell.picker.highlight(),
                None,
                "{context} changed the highlight"
            );
            assert_eq!(shell.query, before_query, "{context} changed the query");
            assert_eq!(
                shell.picker.result_count(),
                before_count,
                "{context} changed the result count",
            );
            assert!(
                shell.pending_selection.is_none(),
                "{context} staged a selection",
            );
            assert!(
                shell.take_pending_write().is_none(),
                "{context} staged a write",
            );
            assert!(
                shell.take_pending_visibility().is_none(),
                "{context} staged a visibility change",
            );
            assert!(!shell.is_hidden(), "{context} hid the window");
        }
    }
}

#[test]
fn both_empty_state_messages_keep_the_default_label_ink_and_line_height_in_both_themes() {
    for theme in [Theme::Dark, Theme::Light] {
        for state in EmptyState::ALL {
            let mut shell = shell_in_empty_state(state, Settings::default());
            let ctx = frame_context();
            ctx.set_theme(theme);
            let frame = render_frame_shapes(&mut shell, &ctx, Vec::new());
            assert_history_paints_empty_state(&frame, &shell, Some(state.message()));
            let message = find_history_text(&frame.texts, &shell, state.message());
            let style = ctx.style_of(theme);
            let expected_colour = style.visuals.text_color();
            assert_eq!(
                message.colour,
                expected_colour,
                "{theme:?} / {}: {:?} painted {:?}, not the default label ink {expected_colour:?}",
                state.label(),
                state.message(),
                message.colour,
            );

            let body = TextStyle::Body.resolve(&style);
            let body_height = rounded_font_row_height(&ctx, &body);
            let expected_width = ctx.fonts_mut(|fonts| {
                fonts
                    .layout_no_wrap(
                        state.message().to_owned(),
                        body.clone(),
                        Color32::PLACEHOLDER,
                    )
                    .size()
                    .x
            });
            assert!(
                (message.width - expected_width).abs() <= 0.5,
                "{theme:?} / {}: {:?} painted {} px wide, not the default Body face's {expected_width} px",
                state.label(),
                state.message(),
                message.width,
            );
            let metadata_font = FontId::new(METADATA_FONT_SIZE, body.family);
            let metadata_height = rounded_font_row_height(&ctx, &metadata_font);
            let height = galley_height(message);
            assert!(
                (height - body_height).abs() <= 0.1,
                "{theme:?} / {}: {:?} galley height is {height} px, not the Body line height {body_height} px",
                state.label(),
                state.message(),
            );
            assert!(
                (height - metadata_height).abs() > 0.1,
                "{theme:?} / {}: {:?} galley height {height} px matches the metadata line height {metadata_height} px",
                state.label(),
                state.message(),
            );
            assert_eq!(
                message.rows,
                1,
                "{theme:?} / {}: {:?} wrapped onto {} visual rows",
                state.label(),
                state.message(),
                message.rows,
            );
            assert!(
                !message.elided,
                "{theme:?} / {}: {:?} was elided",
                state.label(),
                state.message(),
            );
        }
    }
}

/// Renders `state`'s empty state under `settings` and returns its painted
/// message and the rect signatures over it.
fn render_empty_state_message(state: EmptyState, settings: Settings) -> (PaintedText, Vec<String>) {
    let mut shell = shell_in_empty_state(state, settings);
    let ctx = frame_context();
    let frame = render_frame_shapes_in_window(window_rect(), &mut shell, &ctx, Vec::new());
    assert_history_paints_empty_state(&frame, &shell, Some(state.message()));
    assert_message_centred_in_history_viewport(&frame, &shell, &ctx, window_rect(), state);
    let message = find_history_text(&frame.texts, &shell, state.message()).clone();
    let bounds = painted_text_bounds(&message);
    let rects = rect_signatures(&rects_intersecting(&frame, bounds));
    (message, rects)
}

#[test]
fn the_left_pane_metadata_setting_changes_neither_empty_state_message() {
    for state in EmptyState::ALL {
        let (metadata_hidden, hidden_rects) =
            render_empty_state_message(state, Settings::default());
        let (metadata_shown, shown_rects) = render_empty_state_message(
            state,
            Settings {
                left_pane_metadata: true,
                ..Settings::default()
            },
        );
        let context = format!("{} with Left-Pane Metadata shown", state.label());
        assert_same_painted_message(&metadata_hidden, &metadata_shown, &context);
        assert_eq!(
            shown_rects, hidden_rects,
            "{context}: the painted rects over the message changed",
        );
    }
}

const KEYBIND_CAPTURE_PLACEHOLDER: &str = "Press a key combination…";

/// A point in the empty stretch of the Settings header between the title and
/// Done, clear of every control.
fn empty_header_point(frame: &PaintedFrame) -> Pos2 {
    let title = find_text(&frame.texts, "Settings");
    let done = find_text(&frame.texts, "Done");
    pos2((title.left + title.width + done.left) / 2.0, title.centre.y)
}

/// The painted text inside the Global Keybind field named `content`, read from
/// the field's row band.
fn keybind_field_text<'a>(frame: &'a PaintedFrame, content: &str) -> &'a PaintedText {
    let label = find_text(&frame.texts, "Global Keybind");
    texts_in_band(&frame.texts, row_band(label))
        .into_iter()
        .find(|text| text.text == content)
        .unwrap_or_else(|| panic!("the Global Keybind field paints no text {content:?}"))
}

/// Hovering the Global Keybind field paints the same 1 px accent border that
/// keyboard focus does while keeping its background fill unchanged; leaving
/// clears the border again.
#[test]
fn hovering_the_keybind_field_paints_the_focus_border_without_changing_its_background() {
    let (mut shell, ctx, settled) = settled_settings_frame();
    let band = row_band(find_text(&settled.texts, "Global Keybind"));
    let field_fill = |frame: &PaintedFrame| -> PaintedRect {
        let rects: Vec<&PaintedRect> = rects_in_band(&frame.rects, band)
            .into_iter()
            .filter(|rect| rect.fill != Color32::TRANSPARENT)
            .collect();
        assert_eq!(
            rects.len(),
            1,
            "the Global Keybind row paints {} filled field rects, not one",
            rects.len()
        );
        rects[0].clone()
    };
    let settled_fill = field_fill(&settled);
    let centre = keybind_field_text(&settled, &shell.settings().keybind.to_string()).centre;

    let hovered = render_frame_shapes(&mut shell, &ctx, move_to(centre));
    let hovered_fill = field_fill(&hovered);
    assert_eq!(
        hovered_fill.rect, settled_fill.rect,
        "hovering moved or resized the Global Keybind field"
    );
    assert_eq!(
        hovered_fill.fill, settled_fill.fill,
        "hovering changed the Global Keybind field background"
    );
    assert_one_accent_border(
        &hovered,
        "Global Keybind",
        hovered_fill.rect,
        "hovering the Global Keybind field",
    );

    let away = render_frame_shapes(&mut shell, &ctx, move_to(pos2(5.0, 5.0)));
    let away_accent = accent_stroked_rects_in_row(&away, "Global Keybind");
    assert!(
        away_accent.is_empty(),
        "leaving the Global Keybind field left its accent border: {away_accent:?}"
    );

    let keybind_id = Id::unique("rappel_settings_keybind");
    ctx.memory_mut(|memory| memory.request_focus(keybind_id));
    let focused = render_frame_shapes(&mut shell, &ctx, Vec::new());
    let focused_fill = field_fill(&focused);
    assert_eq!(
        focused_fill.fill, settled_fill.fill,
        "keyboard focus changed the Global Keybind field background"
    );
    assert_one_accent_border(
        &focused,
        "Global Keybind",
        focused_fill.rect,
        "the focused Global Keybind field",
    );
}

fn key_event(key: eframe::egui::Key) -> Vec<Event> {
    vec![Event::Key {
        key,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: Modifiers::NONE,
    }]
}

fn secondary_click_at(pos: Pos2) -> Vec<Event> {
    vec![
        Event::PointerMoved(pos),
        Event::PointerButton {
            pos,
            button: PointerButton::Secondary,
            pressed: true,
            modifiers: Modifiers::NONE,
        },
        Event::PointerButton {
            pos,
            button: PointerButton::Secondary,
            pressed: false,
            modifiers: Modifiers::NONE,
        },
    ]
}

/// Clicks the Global Keybind field to start capture, settling one capture frame
/// and asserting the placeholder paints.
fn start_capture_by_click(
    shell: &mut UiShell,
    ctx: &eframe::egui::Context,
    settled: &PaintedFrame,
) -> PaintedFrame {
    let saved_keybind = shell.settings().keybind;
    let field = keybind_field_text(settled, &saved_keybind.to_string()).centre;
    render_frame_shapes(shell, ctx, click_at(field));
    assert!(
        shell.capturing_keybind,
        "clicking the Global Keybind field did not start capture"
    );
    let capturing = render_frame_shapes(shell, ctx, Vec::new());
    assert_capture_placeholder_painted(&capturing);
    capturing
}

fn assert_capture_placeholder_painted(frame: &PaintedFrame) {
    keybind_field_text(frame, KEYBIND_CAPTURE_PLACEHOLDER);
}

/// Asserts capture was cancelled without closing settings or changing the
/// saved keybind.
fn assert_capture_cancelled(shell: &UiShell, saved_keybind: Keybind, context: &str) {
    assert!(
        !shell.capturing_keybind,
        "{context}: an outside click did not cancel keybind capture"
    );
    assert!(
        shell.settings_open(),
        "{context}: an outside click during keybind capture closed the settings screen"
    );
    assert_eq!(
        shell.settings().keybind,
        saved_keybind,
        "{context}: an outside click during keybind capture changed the saved keybind"
    );
}

/// Asserts a following settings frame paints the saved keybind text and no
/// capture placeholder.
fn assert_keybind_field_shows_saved(frame: &PaintedFrame, saved_keybind: Keybind) {
    let text = saved_keybind.to_string();
    find_text(&frame.texts, &text);
    assert!(
        !frame
            .texts
            .iter()
            .any(|text| text.text == KEYBIND_CAPTURE_PLACEHOLDER),
        "the capture-cancelled field still paints {KEYBIND_CAPTURE_PLACEHOLDER:?}"
    );
}

#[test]
fn an_outside_click_after_clicking_the_keybind_field_cancels_capture() {
    let (mut shell, ctx, settled) = settled_settings_frame();
    let saved_keybind = shell.settings().keybind;
    let capturing = start_capture_by_click(&mut shell, &ctx, &settled);
    let outside = empty_header_point(&capturing);

    render_frame_shapes(&mut shell, &ctx, click_at(outside));
    assert_capture_cancelled(&shell, saved_keybind, "mouse-started capture");

    let after = render_frame_shapes(&mut shell, &ctx, Vec::new());
    assert_keybind_field_shows_saved(&after, saved_keybind);
}

#[test]
fn an_outside_click_after_keyboard_activation_cancels_capture() {
    for key in [eframe::egui::Key::Enter, eframe::egui::Key::Space] {
        let (mut shell, ctx, _) = settled_settings_frame();
        let saved_keybind = shell.settings().keybind;
        let keybind_id = Id::unique("rappel_settings_keybind");
        ctx.memory_mut(|memory| memory.request_focus(keybind_id));
        render_frame_shapes(&mut shell, &ctx, Vec::new());
        assert!(
            ctx.memory(|memory| memory.has_focus(keybind_id)),
            "{key:?}: the Global Keybind field did not take focus"
        );

        render_frame_shapes(&mut shell, &ctx, key_event(key));
        assert!(
            shell.capturing_keybind,
            "{key:?}: keyboard activation did not start keybind capture"
        );
        let capturing = render_frame_shapes(&mut shell, &ctx, Vec::new());
        assert_capture_placeholder_painted(&capturing);

        let outside = empty_header_point(&capturing);
        render_frame_shapes(&mut shell, &ctx, click_at(outside));
        assert_capture_cancelled(
            &shell,
            saved_keybind,
            &format!("{key:?} keyboard-started capture"),
        );

        let after = render_frame_shapes(&mut shell, &ctx, Vec::new());
        assert_keybind_field_shows_saved(&after, saved_keybind);
    }
}

#[test]
fn clicking_another_control_while_capturing_cancels_only_capture() {
    let (mut shell, ctx, settled) = settled_settings_frame();
    let saved_keybind = shell.settings().keybind;
    let saved_hints = shell.settings().white_space_hints;
    let capturing = start_capture_by_click(&mut shell, &ctx, &settled);
    let container = settings_container(&capturing, "White-Space Hints");
    let (_, hide_cell) = choice_cells(container);

    render_frame_shapes(&mut shell, &ctx, click_at(hide_cell.center()));
    assert_capture_cancelled(&shell, saved_keybind, "clicking another control");
    assert_eq!(
        shell.settings().white_space_hints,
        saved_hints,
        "clicking the White-Space Hints Hide segment during capture changed that setting"
    );
}

#[test]
fn clicking_done_while_capturing_cancels_only_capture() {
    let (mut shell, ctx, settled) = settled_settings_frame();
    let saved_keybind = shell.settings().keybind;
    let capturing = start_capture_by_click(&mut shell, &ctx, &settled);
    let done = find_text(&capturing.texts, "Done").centre;

    render_frame_shapes(&mut shell, &ctx, click_at(done));
    assert_capture_cancelled(&shell, saved_keybind, "clicking Done");
}

#[test]
fn clicking_inside_the_keybind_field_while_capturing_keeps_capture_active() {
    let (mut shell, ctx, settled) = settled_settings_frame();
    let saved_keybind = shell.settings().keybind;
    let capturing = start_capture_by_click(&mut shell, &ctx, &settled);
    let inside = keybind_field_text(&capturing, KEYBIND_CAPTURE_PLACEHOLDER).centre;

    render_frame_shapes(&mut shell, &ctx, click_at(inside));
    assert!(
        shell.capturing_keybind,
        "clicking inside the Global Keybind field canceled keybind capture"
    );
    assert!(
        shell.settings_open(),
        "clicking inside the Global Keybind field closed the settings screen"
    );
    assert_eq!(
        shell.settings().keybind,
        saved_keybind,
        "clicking inside the Global Keybind field changed the saved keybind"
    );
    let after = render_frame_shapes(&mut shell, &ctx, Vec::new());
    assert_capture_placeholder_painted(&after);
}

#[test]
fn a_secondary_outside_click_does_not_cancel_keybind_capture() {
    let (mut shell, ctx, settled) = settled_settings_frame();
    let saved_keybind = shell.settings().keybind;
    let capturing = start_capture_by_click(&mut shell, &ctx, &settled);
    let outside = empty_header_point(&capturing);

    render_frame_shapes(&mut shell, &ctx, secondary_click_at(outside));
    assert!(
        shell.capturing_keybind,
        "a secondary click outside the Global Keybind field canceled keybind capture"
    );
    assert!(
        shell.settings_open(),
        "a secondary click outside the Global Keybind field closed the settings screen"
    );
    assert_eq!(
        shell.settings().keybind,
        saved_keybind,
        "a secondary click outside the Global Keybind field changed the saved keybind"
    );
    let after = render_frame_shapes(&mut shell, &ctx, Vec::new());
    assert_capture_placeholder_painted(&after);
}
