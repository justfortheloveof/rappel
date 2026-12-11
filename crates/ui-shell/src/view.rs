//! Rendering of the normal view. Widgets read core values and hold no policy.

use eframe::egui::{
    self, Align, Align2, Color32, FontFamily, FontId, FontSelection, Id, Rect, RichText, Sense,
    Stroke, StrokeKind, TextStyle, Vec2, WidgetText, text::LayoutJob,
};
use rappel_core::{
    Entry, FilterMode, Focus, LeftPaneMetadata, Picker, PickerResult, RecencyTime, WhiteSpaceHints,
};

use crate::format::{
    DisplaySegment, HintMark, age, display_segments, gutter_digit_count, hint_mark_positions,
    single_line, split_per_line,
};
use crate::layout::{PaneLayout, RowMeasure};
use crate::marked_label::clickable_label_with_marks;
use crate::{
    ACCENT, BOLD_FONT_NAME, DragState, FILTER_ROW_HEIGHT, GEAR_FONT_SIZE, GEAR_GLYPH, GEAR_SIZE,
    GEAR_X_OFFSET, MATCH_CHIP, MATCH_INK, accent_fill, scroll_content_margin,
};

const EMPTY_LEFT: &str = "No matches";
/// Shared fixed band between a pane's content and the window/divider edges.
pub(crate) const PANE_INSET: f32 = 8.0;
/// The vertical gap between adjacent Entries in the history list. Zero: rows
/// tile edge-to-edge, so the band painted over one Entry reaches the rows
/// above and below with no unpainted strip between them.
const ROW_GAP: f32 = 0.0;
/// The vertical padding each Entry keeps between its content and its row edge.
/// With no gap between rows, this padding is the band's whole reach past the
/// content: a row's band is its full slot in the list.
const ROW_PADDING: f32 = 8.0;
/// The width of the Accent bar painted at a highlighted row's left edge.
const ACCENT_BAR_WIDTH: f32 = 3.0;
/// The metadata line's face, quieter than the 13 px content it accompanies.
const METADATA_FONT_SIZE: f32 = 11.0;
/// The gap between the Details pane's Line-number gutter and its text.
const GUTTER_GAP: f32 = PANE_INSET / 2.0;

/// A widget-only intent; core policy is applied by the shell.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) enum PaneEvent {
    EntryClicked(usize),
    EntryDoubleClicked(usize),
    /// A primary press in the pane, for returning focus to the filter.
    PanePressed,
}

/// What the filter row reported from this frame, for the shell to apply.
pub(crate) struct FilterRowReport {
    /// A primary press inside the filter field.
    pub pressed: bool,
    /// A click on the gear, which opens the settings.
    pub gear_clicked: bool,
}

/// A gesture on the divider or the edge grip, with pointer x in window space.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum PaneGesture {
    DividerDoubleClick,
    DividerDragStart,
    DividerDrag(f32),
    DividerDragEnd,
    GripDoubleClick,
    GripDragStart,
    GripDrag(f32),
    GripDragEnd,
}

/// The four gestures one grip can emit.
pub(crate) struct GestureKinds {
    pub double_click: PaneGesture,
    pub drag_start: PaneGesture,
    pub drag: fn(f32) -> PaneGesture,
    pub drag_end: PaneGesture,
}

/// A primary press inside `rect` this frame, read from the raw pointer state:
/// registering another `interact` over the rect would steal the labels'
/// drag-to-select sense.
fn pressed_inside(ctx: &egui::Context, rect: Rect) -> bool {
    ctx.input(|input| {
        input.pointer.button_pressed(egui::PointerButton::Primary)
            && input
                .pointer
                .interact_pos()
                .is_some_and(|pos| rect.contains(pos))
    })
}

pub(crate) fn filter_row(
    ui: &mut egui::Ui,
    query: &mut String,
    mode: FilterMode,
    filter_id: Id,
    gear_id: Id,
    focus: Focus,
) -> FilterRowReport {
    // The hint names the active mode, so it doubles as a live mode indicator.
    let hint = match mode {
        FilterMode::Fuzzy => "Filter… (fuzzy)",
        FilterMode::Substring => "Filter… (substring)",
    };
    ui.horizontal(|ui| {
        let spacing = ui.spacing().item_spacing.x;
        let width = (ui.available_width() - GEAR_SIZE - spacing).max(0.0);
        let focused = ui.memory(|memory| memory.has_focus(filter_id));
        let stroke = if focused {
            ui.visuals().widgets.inactive.bg_stroke
        } else {
            Stroke::NONE
        };
        let frame = egui::Frame::new()
            .fill(ui.visuals().widgets.inactive.weak_bg_fill)
            .inner_margin(egui::Margin::symmetric(6, 4))
            .corner_radius(4.0)
            .stroke(stroke);
        let filter_response = ui.add_sized(
            [width, FILTER_ROW_HEIGHT],
            egui::TextEdit::singleline(query)
                .id(filter_id)
                .hint_text(hint)
                .align(Align2::LEFT_CENTER)
                .frame(frame)
                .event_filter(egui::EventFilter {
                    tab: true,
                    horizontal_arrows: true,
                    vertical_arrows: true,
                    escape: true,
                }),
        );
        let pressed = pressed_inside(ui.ctx(), filter_response.rect);
        FilterRowReport {
            pressed,
            gear_clicked: gear(ui, gear_id, filter_response.rect.center().y, focus),
        }
    })
    .inner
}

/// A borderless gear glyph in ACCENT with a translucent accent hover fill.
fn gear(ui: &mut egui::Ui, id: Id, center_y: f32, focus: Focus) -> bool {
    let allocation = ui.allocate_rect(
        Rect::from_center_size(
            egui::pos2(ui.cursor().min.x + GEAR_SIZE / 2.0, center_y),
            Vec2::splat(GEAR_SIZE),
        ),
        Sense::hover(),
    );
    let response = ui.interact(allocation.rect, id, Sense::CLICK);
    let painter = ui.painter();
    if response.hovered() {
        painter.rect_filled(allocation.rect, 4.0, accent_fill());
    }

    painter.text(
        allocation.rect.center() - Vec2::new(GEAR_X_OFFSET, 0.0),
        Align2::CENTER_CENTER,
        GEAR_GLYPH,
        FontId::proportional(GEAR_FONT_SIZE),
        ACCENT,
    );
    // Core focus is the source of truth: a non-focusable sense cannot report
    // egui focus, and native navigation must stay off the normal screen.
    if focus == Focus::Gear {
        painter.rect_stroke(
            allocation.rect,
            4.0,
            Stroke::new(2.0, ACCENT),
            StrokeKind::Middle,
        );
    }
    response.clicked()
}

/// Presentation inputs that change how the left pane is drawn this frame.
pub(crate) struct LeftPaneView {
    pub metadata: LeftPaneMetadata,
    pub white_space_hints: WhiteSpaceHints,
    pub scroll_to_highlight: bool,
}

/// Presentation inputs that change how the right pane is drawn this frame.
pub(crate) struct RightPaneView {
    pub white_space_hints: WhiteSpaceHints,
    pub show_gutter: bool,
    pub scroll_to_top: bool,
}

/// Draws the history list and measures its rows when it draws at least one.
pub(crate) fn left_pane(
    ui: &mut egui::Ui,
    picker: &Picker,
    now: RecencyTime,
    view: LeftPaneView,
) -> (Vec<PaneEvent>, Option<RowMeasure>) {
    let LeftPaneView {
        metadata,
        white_space_hints,
        scroll_to_highlight,
    } = view;
    let mut events = Vec::new();

    // Invisible frame: keeps the right edge of every row off the divider.
    let frame = egui::Frame::new().inner_margin(egui::Margin {
        right: PANE_INSET as i8,
        ..Default::default()
    });
    let drawn = frame.show(ui, |ui| {
        ui.add_space(PANE_INSET);
        // Read once per frame, before any row is painted: the metadata setting
        // is global, so every row has the same slot height, and the slot is
        // what the scroll area and paging measure.
        let content_height = row_content_height(ui, metadata);
        let slot_height = content_height + 2.0 * ROW_PADDING;
        // Local to the list: the gap between Entries. It must not be set on
        // the outer frame, where it would also widen the space above the
        // scroll area and move the list's frame. It is read before the rows
        // are laid out, so the window maps the viewport onto the row grid.
        ui.spacing_mut().item_spacing.y = ROW_GAP;
        let result_count = picker.result_count();
        let scroll = egui::ScrollArea::vertical()
            .id_salt("left_pane")
            .auto_shrink([false, false])
            .max_height(ui.available_height() - PANE_INSET)
            .content_margin(scroll_content_margin())
            .show_rows(ui, slot_height, result_count, |ui, rows| {
                if result_count == 0 {
                    ui.label(EMPTY_LEFT);
                    return None;
                }
                // Only the rows in the window are laid out, starting at the
                // top of the content. The reveal therefore works from the
                // row's rank whether or not it is painted: its top is the
                // first painted row's top plus its distance down the uniform
                // grid.
                if scroll_to_highlight && let Some(highlight) = picker.highlight() {
                    let row_top =
                        ui.max_rect().top() + (highlight as f32 - rows.start as f32) * slot_height;
                    let rect = Rect::from_min_size(
                        egui::pos2(ui.max_rect().left(), row_top),
                        Vec2::new(ui.max_rect().width(), slot_height),
                    );
                    // `None` aligns means the smallest move that reveals it.
                    ui.scroll_to_rect(rect, None);
                }
                for rank in rows {
                    let result = picker
                        .result_at(rank)
                        .expect("a rank inside the result window");
                    let highlighted = picker.highlight() == Some(rank);
                    let (content, marks, details) =
                        left_row_parts(ui, &result, now, metadata, white_space_hints, highlighted);
                    let row_origin = ui.cursor().min;
                    let row_width = ui.available_width();
                    egui::Frame::new()
                        .inner_margin(egui::Margin {
                            // The widened left inset reserves the Accent bar,
                            // so the gap behind the bar matches the band's
                            // reserved right edge.
                            left: (PANE_INSET + ACCENT_BAR_WIDTH) as i8,
                            right: PANE_INSET as i8,
                            top: ROW_PADDING as i8,
                            bottom: ROW_PADDING as i8,
                        })
                        .show(ui, |ui| {
                            // Centered, not justified: a justified layout
                            // pushes leading/trailing whitespace outside the
                            // label's selectable rect, where no drag can
                            // reach it. The row only needs vertical centering.
                            ui.allocate_ui_with_layout(
                                Vec2::new(ui.available_width(), content_height),
                                egui::Layout::from_main_dir_and_cross_align(
                                    egui::Direction::TopDown,
                                    Align::LEFT,
                                ),
                                |ui| {
                                    ui.spacing_mut().item_spacing.y = 0.0;
                                    clickable_label_with_marks(
                                        ui,
                                        egui::Label::new(content)
                                            .truncate()
                                            .sense(Sense::CLICK)
                                            .halign(Align::LEFT)
                                            .show_tooltip_when_elided(false),
                                        &marks,
                                    );
                                    if let Some(details) = details {
                                        // Not selectable: a drag across the row
                                        // copies no metadata text.
                                        ui.add(
                                            egui::Label::new(entry_metadata(details, ui))
                                                .halign(Align::LEFT)
                                                .selectable(false),
                                        );
                                    }
                                },
                            );
                        });
                    // The slot is the analytic height of the whole row, so the
                    // click target, the band and the next row's origin agree
                    // with what the scroll area reserved for this row.
                    let row_rect =
                        Rect::from_min_size(row_origin, Vec2::new(row_width, slot_height));
                    // Registered after the frame so the full-width row, not the
                    // inset label, stays the click target.
                    let response = ui.interact(
                        row_rect,
                        ui.scope_id().with(("left_row", rank)),
                        Sense::CLICK,
                    );
                    if highlighted {
                        ui.painter().rect_filled(response.rect, 3.0, accent_fill());
                        ui.painter().rect_filled(
                            Rect::from_min_size(
                                response.rect.min,
                                Vec2::new(ACCENT_BAR_WIDTH, response.rect.height()),
                            ),
                            3.0,
                            ACCENT,
                        );
                    }
                    if response.double_clicked() {
                        events.push(PaneEvent::EntryDoubleClicked(rank));
                    } else if response.clicked() {
                        events.push(PaneEvent::EntryClicked(rank));
                    }
                }
                Some(slot_height)
            });
        scroll.inner.map(|slot_height| RowMeasure {
            viewport: scroll.inner_rect.height(),
            row_height: slot_height,
            // The constant, not a spacing read: this scope still carries the
            // inherited 3 px default, the zero set in the scroll closure does
            // not propagate up.
            gap: ROW_GAP,
        })
    });
    if pressed_inside(ui.ctx(), drawn.response.rect) {
        events.push(PaneEvent::PanePressed);
    }
    (events, drawn.inner)
}

/// The height one line of the installed proportional face at this size takes.
fn line_height(ui: &egui::Ui, size: f32) -> f32 {
    ui.painter()
        .fonts_mut(|fonts| fonts.row_height(&FontId::new(size, FontFamily::Proportional)))
}

/// One line's painted height: the face's row height rounded to the pixel grid,
/// exactly as the text layout rounds a galley's rows. The unrounded metric is
/// fractional, but a painted row is not.
fn painted_line_height(ui: &egui::Ui, size: f32) -> f32 {
    let pixels_per_point = ui.ctx().pixels_per_point();
    (line_height(ui, size) * pixels_per_point).round() / pixels_per_point
}

/// The height of the content one Entry's row holds, as painted: the content
/// line always, the metadata line when shown. The row frame then adds the
/// padding around it.
///
/// Both faces the content can use — regular and the matched text's bold face —
/// share one row height, so every row is the same height and the scroll area
/// can reserve its slot before any row is painted.
fn row_content_height(ui: &egui::Ui, metadata: LeftPaneMetadata) -> f32 {
    let content = painted_line_height(ui, TextStyle::Body.resolve(ui.style()).size);
    if metadata == LeftPaneMetadata::none() {
        content
    } else {
        content + painted_line_height(ui, METADATA_FONT_SIZE)
    }
}

/// Builds the two display lines separately so the second can be omitted when
/// there is no metadata. The marks follow the content line's characters.
fn left_row_parts(
    ui: &egui::Ui,
    result: &PickerResult<'_>,
    now: RecencyTime,
    metadata: LeftPaneMetadata,
    hints: WhiteSpaceHints,
    highlighted: bool,
) -> (WidgetText, Vec<HintMark>, Option<String>) {
    // Hints precede single_line so the spaces substituted for newlines stay plain.
    let segments: Vec<DisplaySegment> = display_segments(result.text(), result.ranges(), hints)
        .into_iter()
        .map(|segment| DisplaySegment {
            text: single_line(&segment.text),
            ..segment
        })
        .collect();
    // The accent wash paints over the row, so the highlighted row inks its
    // content with the brighter token to stay as bright as the other rows.
    let foreground = if highlighted {
        ui.visuals().widgets.hovered.fg_stroke.color
    } else {
        ui.visuals().widgets.inactive.fg_stroke.color
    };
    let marks = hint_mark_positions(&segments);
    let job = content_job(&segments, ui, foreground);
    let details = metadata_details(metadata, result, now);
    (
        WidgetText::LayoutJob(job.into()),
        marks,
        (!details.is_empty()).then_some(details),
    )
}

fn metadata_details(
    metadata: LeftPaneMetadata,
    result: &PickerResult<'_>,
    now: RecencyTime,
) -> String {
    let mut details = Vec::new();
    if metadata.contains(LeftPaneMetadata::age()) {
        details.push(age_text(result.entry(), now));
    }
    if metadata.contains(LeftPaneMetadata::char_count()) {
        details.push(count_text(result));
    }
    if metadata.contains(LeftPaneMetadata::line_count()) {
        details.push(line_count_text(result));
    }
    details.join(" · ")
}

fn age_text(entry: &Entry, now: RecencyTime) -> String {
    age(elapsed(now, entry))
}

fn count_text(result: &PickerResult<'_>) -> String {
    format!("{} chars", result.char_count())
}

fn line_count_text(result: &PickerResult<'_>) -> String {
    format!("{} lines", result.line_count())
}

fn right_pane_metadata(result: &PickerResult<'_>, now: RecencyTime) -> String {
    format!(
        "{} · {} · {}",
        age_text(result.entry(), now),
        count_text(result),
        line_count_text(result)
    )
}

pub(crate) fn right_pane(
    ui: &mut egui::Ui,
    picker: &Picker,
    now: RecencyTime,
    view: RightPaneView,
) -> Option<PaneEvent> {
    let RightPaneView {
        white_space_hints: hints,
        show_gutter,
        scroll_to_top,
    } = view;
    let highlighted = picker.highlighted();
    // Invisible frame: keeps the metadata line and content off the divider.
    let frame = egui::Frame::new().inner_margin(egui::Margin {
        left: PANE_INSET as i8,
        ..Default::default()
    });
    let drawn = frame.show(ui, |ui| {
        // Only this pane suppresses item spacing, so the explicit gap
        // below the metadata line measures exactly one pane inset.
        ui.spacing_mut().item_spacing.y = 0.0;
        ui.add_space(PANE_INSET);
        if let Some(result) = highlighted {
            // Not selectable: a drag across the line copies no metadata text.
            ui.add(
                egui::Label::new(entry_metadata(right_pane_metadata(&result, now), ui))
                    .selectable(false),
            );
        }
        ui.add_space(PANE_INSET);
        let mut area = egui::ScrollArea::vertical()
            .id_salt("right_pane")
            .auto_shrink([false, false])
            .max_height(ui.available_height() - PANE_INSET)
            .content_margin(scroll_content_margin());
        if scroll_to_top {
            area = area.vertical_scroll_offset(0.0);
        }
        area.show(ui, |ui| {
            let Some(result) = highlighted else {
                return;
            };
            if show_gutter {
                numbered_rows(ui, &result, hints);
            } else {
                let (text, marks) = rich_text(ui, &result, hints);
                clickable_label_with_marks(ui, egui::Label::new(text).wrap(), &marks);
            }
        });
    });
    pressed_inside(ui.ctx(), drawn.response.rect).then_some(PaneEvent::PanePressed)
}

/// One row per logical line: a top-aligned gutter cell, then the line's text,
/// which wraps in the rest of the row. Only a line's first visual row has a
/// number. The line's label carries its own white-space hints, painted over
/// its text; the gutter numbers stay painted text, part of no label.
fn numbered_rows(ui: &mut egui::Ui, result: &PickerResult<'_>, hints: WhiteSpaceHints) {
    let lines = split_per_line(&display_segments(result.text(), result.ranges(), hints));
    let color = ui.visuals().widgets.inactive.fg_stroke.color;
    let number_color = ui.visuals().weak_text_color();
    // The digits' face is the one the content's font selection resolves to,
    // so the column width and the cell height fit the face actually painted.
    let number_font = FontSelection::Default.resolve(ui.style());
    let gutter = gutter_width(ui, gutter_digit_count(result.line_count()), &number_font);
    let cell_height = line_height(ui, number_font.size);
    for (index, line) in lines.iter().enumerate() {
        ui.horizontal_top(|ui| {
            ui.spacing_mut().item_spacing.x = 0.0;
            let (cell, _) = ui.allocate_exact_size(Vec2::new(gutter, cell_height), Sense::hover());
            paint_gutter_number(ui, &(index + 1).to_string(), number_color, cell);
            ui.add_space(GUTTER_GAP);
            let marks = hint_mark_positions(line);
            let text = WidgetText::LayoutJob(content_job(line, ui, color).into());
            clickable_label_with_marks(ui, egui::Label::new(text).wrap(), &marks);
        });
    }
}

/// Paints one gutter number right-aligned in its cell, as a galley laid out
/// through the same job mechanism as the content's: the same font selection
/// and the sections' `Align::TOP`. Both galleys then place their first visual
/// row from one baseline formula — same face, same size, same vertical
/// alignment — so the number sits on its line's baseline at any
/// pixels-per-point, with no offset of its own to tune.
fn paint_gutter_number(ui: &egui::Ui, number: &str, color: Color32, cell: Rect) {
    let mut job = LayoutJob::default();
    RichText::new(number.to_owned()).append_to(
        &mut job,
        ui.style(),
        FontSelection::Default,
        Align::TOP,
    );
    let galley = ui.painter().layout_job(job);
    let rect = Align2::RIGHT_TOP.anchor_size(cell.right_top(), galley.size());
    ui.painter().galley(rect.min, galley, color);
}

/// The width of `digits` decimal digits in `font`. Each digit is measured at
/// its widest so that any number with that many digits fits.
fn gutter_width(ui: &egui::Ui, digits: usize, font: &FontId) -> f32 {
    let widest = ui.painter().fonts_mut(|fonts| {
        ('0'..='9')
            .map(|digit| fonts.glyph_width(font, digit))
            .fold(0.0, f32::max)
    });
    widest * digits as f32
}

/// The Details pane's one wrapping label: the entry as a layout job, plus the
/// marks to paint over it. The text keeps its newlines, and the marks follow
/// each wrapped row.
fn rich_text(
    ui: &egui::Ui,
    result: &PickerResult<'_>,
    hints: WhiteSpaceHints,
) -> (WidgetText, Vec<HintMark>) {
    let segments = display_segments(result.text(), result.ranges(), hints);
    let marks = hint_mark_positions(&segments);
    let color = ui.visuals().widgets.inactive.fg_stroke.color;
    let job = content_job(&segments, ui, color);
    (WidgetText::LayoutJob(job.into()), marks)
}

/// Entry metadata is quieter than the content it accompanies. Keeping this
/// style in one place leaves every content section at Body 13 px.
fn entry_metadata(text: String, ui: &egui::Ui) -> RichText {
    RichText::new(text)
        .size(METADATA_FONT_SIZE)
        .color(ui.visuals().weak_text_color())
}

/// How one displayed segment is inked: bold marks a Match, which gets the
/// match ink on its chip. A hint inside a Match takes the same style, and the
/// History row paints its mark over the chip.
#[derive(Debug, PartialEq)]
struct SegmentStyle {
    bold: bool,
    color: Color32,
    chip: Option<Color32>,
}

fn segment_style(segment: &DisplaySegment, foreground: Color32) -> SegmentStyle {
    let (color, chip) = if segment.bold {
        (MATCH_INK, Some(MATCH_CHIP))
    } else {
        (foreground, None)
    };
    SegmentStyle {
        bold: segment.bold,
        color,
        chip,
    }
}

/// Shared content styling: matches are green chips, plain text keeps the
/// pane's foreground, and bold keeps the bundled face at Body size. Hint marks
/// get no style here; the History row paints them over the text.
fn content_job(segments: &[DisplaySegment], ui: &egui::Ui, foreground: Color32) -> LayoutJob {
    let mut job = LayoutJob::default();
    for segment in segments {
        let style = segment_style(segment, foreground);
        append_styled_text(&mut job, &segment.text, style, ui.style());
    }
    job
}

fn append_styled_text(
    job: &mut LayoutJob,
    text: &str,
    style: SegmentStyle,
    egui_style: &egui::Style,
) {
    let mut rich = RichText::new(text.to_owned()).color(style.color);
    if style.bold {
        let bold_id = FontId::new(
            TextStyle::Body.resolve(egui_style).size,
            FontFamily::Name(BOLD_FONT_NAME.into()),
        );
        rich = rich.font(bold_id);
    }
    let first_section = job.sections.len();
    rich.append_to(job, egui_style, FontSelection::Default, Align::TOP);
    if let Some(chip) = style.chip {
        for section in &mut job.sections[first_section..] {
            section.format.background = chip;
            // The chip hugs the Match's cells: egui grows a section's
            // background by this much on every side of the glyph cells, and
            // its default is 1.0. Any growth bleeds into the rows above and
            // below, where chips overlap and double their translucent fill,
            // and into the spaces beside the Match, hiding whether a space
            // belongs to it.
            section.format.expand_bg = 0.0;
        }
    }
}

fn elapsed(now: RecencyTime, entry: &Entry) -> std::time::Duration {
    now.get().saturating_sub(entry.recency().get())
}

pub(crate) fn pill_width(label: &str) -> f32 {
    label.chars().count() as f32 * 6.5 + 14.0
}

/// Paints the divider (or the edge grip) and reports its gesture.
pub(crate) fn pane_grip(
    ui: &mut egui::Ui,
    area: Rect,
    layout: PaneLayout,
    drag: DragState,
) -> Option<PaneGesture> {
    if layout.right_visible {
        divider(ui, area, layout.left, drag)
    } else {
        edge_grip(ui, area, drag)
    }
}

fn divider(ui: &mut egui::Ui, area: Rect, left_width: f32, drag: DragState) -> Option<PaneGesture> {
    let x = area.left() + left_width;
    let rect = Rect::from_x_y_ranges((x - 4.0)..=(x + 4.0), area.top()..=area.bottom());
    let response = ui.interact(rect, ui.scope_id().with("divider"), Sense::click_and_drag());
    let active = drag == DragState::Divider;
    let hovered = response.hovered() || active;
    let stroke = if hovered {
        Stroke::new(2.0, ACCENT)
    } else {
        Stroke::new(1.0, ui.visuals().widgets.noninteractive.bg_stroke.color)
    };
    ui.painter().line_segment(
        [egui::pos2(x, area.top()), egui::pos2(x, area.bottom())],
        stroke,
    );
    let grip = Rect::from_center_size(egui::pos2(x, area.center().y), Vec2::new(6.0, 26.0));
    ui.painter().rect_filled(
        grip,
        3.0,
        if hovered {
            ACCENT
        } else {
            ui.visuals().widgets.noninteractive.bg_stroke.color
        },
    );
    gesture(
        &response,
        GestureKinds {
            double_click: PaneGesture::DividerDoubleClick,
            drag_start: PaneGesture::DividerDragStart,
            drag: PaneGesture::DividerDrag,
            drag_end: PaneGesture::DividerDragEnd,
        },
        ui,
        area,
    )
}

fn edge_grip(ui: &mut egui::Ui, area: Rect, drag: DragState) -> Option<PaneGesture> {
    let x = area.right();
    let rect = Rect::from_x_y_ranges((x - 6.0)..=x, area.top()..=area.bottom());
    let response = ui.interact(
        rect,
        ui.scope_id().with("edge_grip"),
        Sense::click_and_drag(),
    );
    let active = drag == DragState::Grip;
    let hovered = response.hovered() || active;
    let grip = Rect::from_center_size(egui::pos2(x - 3.0, area.center().y), Vec2::new(6.0, 26.0));
    ui.painter().rect_filled(
        grip,
        3.0,
        if hovered {
            ACCENT
        } else {
            ui.visuals().widgets.noninteractive.bg_stroke.color
        },
    );
    gesture(
        &response,
        GestureKinds {
            double_click: PaneGesture::GripDoubleClick,
            drag_start: PaneGesture::GripDragStart,
            drag: PaneGesture::GripDrag,
            drag_end: PaneGesture::GripDragEnd,
        },
        ui,
        area,
    )
}

fn gesture(
    response: &egui::Response,
    kinds: GestureKinds,
    ui: &egui::Ui,
    area: Rect,
) -> Option<PaneGesture> {
    let GestureKinds {
        double_click,
        drag_start,
        drag,
        drag_end,
    } = kinds;
    if response.double_clicked() {
        Some(double_click)
    } else if response.drag_started() {
        Some(drag_start)
    } else if response.dragged() {
        let pointer_x = ui
            .ctx()
            .input(|input| input.pointer.latest_pos().map(|position| position.x))
            .unwrap_or(area.right());
        Some(drag(pointer_x))
    } else if response.drag_stopped() {
        Some(drag_end)
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use eframe::egui::{Color32, Style, text::LayoutJob};
    use rappel_core::{Capture, LeftPaneMetadata, Picker, RecencyTime, Settings};

    use crate::format::DisplaySegment;

    use super::{
        MATCH_CHIP, SegmentStyle, append_styled_text, metadata_details, right_pane_metadata,
        segment_style,
    };

    fn segment(bold: bool, hint: bool) -> DisplaySegment {
        DisplaySegment {
            text: " ".to_owned(),
            bold,
            hint,
        }
    }

    #[test]
    fn a_matched_hint_is_styled_like_a_matched_character() {
        let matched_hint = segment(true, true);
        let matched_plain = segment(true, false);
        assert_eq!(
            segment_style(&matched_hint, Color32::WHITE),
            segment_style(&matched_plain, Color32::WHITE)
        );
    }

    #[test]
    fn an_unmatched_hint_keeps_the_foreground_without_a_chip() {
        assert_eq!(
            segment_style(&segment(false, true), Color32::WHITE),
            SegmentStyle {
                bold: false,
                color: Color32::WHITE,
                chip: None,
            }
        );
    }

    #[test]
    fn a_matched_segment_chips_exactly_its_own_cells() {
        let mut job = LayoutJob::default();
        append_styled_text(
            &mut job,
            "ab",
            segment_style(&segment(true, false), Color32::WHITE),
            &Style::default(),
        );
        assert!(
            !job.sections.is_empty(),
            "a matched segment lays out at least one section"
        );
        for section in &job.sections {
            assert_eq!(section.format.background, MATCH_CHIP);
            // egui grows a section's background on every side of the glyph
            // cells; any growth bleeds past the Match into rows and spaces.
            assert_eq!(section.format.expand_bg, 0.0);
        }
    }

    fn at(seconds: u64) -> RecencyTime {
        RecencyTime::new(Duration::from_secs(seconds))
    }

    fn metadata_of(text: &str, now: RecencyTime) -> String {
        let mut picker = Picker::new(&Settings::default());
        picker.capture(Capture::new(text, at(1)));
        let result = picker
            .highlighted()
            .expect("a captured entry is highlighted");
        right_pane_metadata(&result, now)
    }

    fn left_metadata_of(metadata: LeftPaneMetadata, text: &str, now: RecencyTime) -> String {
        let mut picker = Picker::new(&Settings::default());
        picker.capture(Capture::new(text, at(1)));
        let result = picker
            .highlighted()
            .expect("a captured entry is highlighted");
        metadata_details(metadata, &result, now)
    }

    #[test]
    fn right_pane_metadata_always_shows_age_chars_and_lines() {
        assert_eq!(metadata_of("ab", at(3)), "2s ago · 2 chars · 1 lines");
        assert_eq!(metadata_of("a\nb\n", at(3)), "2s ago · 4 chars · 3 lines");
    }

    #[test]
    fn left_pane_metadata_is_empty_when_no_flag_is_set() {
        assert_eq!(
            left_metadata_of(LeftPaneMetadata::none(), "a\nb", at(3)),
            ""
        );
    }

    #[test]
    fn left_pane_metadata_joins_selected_values_in_pill_order() {
        let age = LeftPaneMetadata::age();
        let char_count = LeftPaneMetadata::char_count();
        let line_count = LeftPaneMetadata::line_count();
        let text = "a\nb";
        let cases = [
            (LeftPaneMetadata::none(), LeftPaneMetadata::none(), ""),
            (age, age, "2s ago"),
            (char_count, char_count, "3 chars"),
            (line_count, line_count, "2 lines"),
            (
                age.union(char_count),
                char_count.union(age),
                "2s ago · 3 chars",
            ),
            (
                age.union(line_count),
                line_count.union(age),
                "2s ago · 2 lines",
            ),
            (
                char_count.union(line_count),
                line_count.union(char_count),
                "3 chars · 2 lines",
            ),
            (
                age.union(char_count).union(line_count),
                line_count.union(char_count).union(age),
                "2s ago · 3 chars · 2 lines",
            ),
        ];

        for (forward, reverse, expected) in cases {
            assert_eq!(
                left_metadata_of(forward, text, at(3)),
                expected,
                "forward {expected}"
            );
            assert_eq!(
                left_metadata_of(reverse, text, at(3)),
                expected,
                "reverse {expected}"
            );
        }
        assert_eq!(left_metadata_of(line_count, "ab", at(3)), "1 lines");
    }
}
