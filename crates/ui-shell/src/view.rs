//! Rendering of the normal view. Widgets read core values and hold no policy.

use eframe::egui::{
    self, Align, Align2, Color32, FontFamily, FontId, FontSelection, Id, Rect, RichText, Sense,
    Stroke, StrokeKind, TextStyle, Vec2, WidgetText, text::LayoutJob,
};
use rappel_core::{FilterMode, Focus, Picker, RecencyTime};

use crate::format::{
    HighlightedEntry, HintMark, HistoryRow, InventoryRow, PreparedSegment, RenderedEntry,
    RenderedLine, gutter_digit_count, history_window_chars,
};
use crate::image_preview::{PreviewDisplay, UnavailableReason};
use crate::layout::{Grip, PaneGesture, PaneLayout, RowMeasure};
use crate::line_window::{LineGeometry, LineMetrics};
use crate::marked_label::{LabelSelectability, clickable_label_with_marks};
use crate::{
    ACCENT, ACCENT_ALPHA, BOLD_FONT_NAME, FILTER_ROW_HEIGHT, GEAR_FONT_SIZE, GEAR_GLYPH, GEAR_SIZE,
    GEAR_X_OFFSET, MATCH_CHIP, MATCH_INK, accent_fill, scroll_content_margin,
};

pub(crate) const NO_CLIPBOARD_HISTORY: &str = "No clipboard history";
pub(crate) const NO_MATCHES: &str = "No matches";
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
/// The width of the Highlight bar painted at a highlighted row's left edge.
const HIGHLIGHT_BAR_WIDTH: f32 = 5.0;
/// The corner radius shared by the Highlight aura, band, bar and rim.
const HIGHLIGHT_CORNER_RADIUS: f32 = 3.0;
/// The outer halo's blur width in points: the soft glow outside the row.
const HIGHLIGHT_AURA_HALO_BLUR: f32 = 10.0;
/// The outer halo's translucency, out of 255.
const HIGHLIGHT_AURA_HALO_ALPHA: u8 = 133;
/// One inner-glow layer of the Highlight aura.
#[derive(Clone, Copy)]
struct HighlightGlow {
    /// The stroke width drawn inside the row rectangle.
    width: f32,
    /// The layer's tone alpha, out of 255.
    alpha: u8,
}
/// The inner glow's stacked inside strokes, from the border inward.
const HIGHLIGHT_AURA_GLOWS: [HighlightGlow; 4] = [
    HighlightGlow {
        width: 4.75,
        alpha: 19,
    },
    HighlightGlow {
        width: 3.4,
        alpha: 29,
    },
    HighlightGlow {
        width: 2.25,
        alpha: 43,
    },
    HighlightGlow {
        width: 1.6,
        alpha: 55,
    },
];
/// The width of the Highlight rim stroke drawn inside the row rectangle.
const HIGHLIGHT_RIM_WIDTH: f32 = 1.0;
/// The Highlight rim's translucency, out of 255.
const HIGHLIGHT_RIM_ALPHA: u8 = 30;
/// The metadata line's face, quieter than the 13 px content it accompanies.
pub(crate) const METADATA_FONT_SIZE: f32 = 11.0;
/// The gap between the Details pane's Line-number gutter and its text.
const GUTTER_GAP: f32 = PANE_INSET / 2.0;
/// The Details pane's explanation for a View-only Entry: it is listed, but the
/// copy cannot be pasted back.
pub(crate) const VIEW_ONLY_EXPLANATION: &str = "View only: the copy cannot be pasted back.";
/// The Details pane's placeholder when a candidate image cannot be decoded.
pub(crate) const IMAGE_PREVIEW_UNAVAILABLE: &str = "Image preview unavailable";
/// The Details pane's placeholder when every candidate image exceeds the
/// preview limits.
pub(crate) const IMAGE_TOO_LARGE_TO_PREVIEW: &str = "Image too large to preview";

/// The colours a highlighted row paints: the Highlight tone the aura, band,
/// bar and rim derive from, the band's translucent wash, the bar's solid
/// fill, the rim's outline, and the ink its text takes.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct HighlightColors {
    /// The row's highlight tone before alpha is applied.
    pub tone: Color32,
    /// The band's translucent wash beneath the row content.
    pub band: Color32,
    /// The bar's solid fill at the row's left edge.
    pub bar: Color32,
    /// The rim's outline around the row rectangle.
    pub rim: Color32,
    /// The row content's ink.
    pub ink: Color32,
}

/// The ink a Restorable highlighted row keeps over the accent wash: pure
/// white in the dark theme and black in the light theme, decoupled from the
/// app's widget visuals because the style freezes those to the inactive ink
/// for the scroll bar.
const RESTORABLE_INK_DARK: Color32 = Color32::WHITE;
const RESTORABLE_INK_LIGHT: Color32 = Color32::BLACK;

/// The highlighted row's colours: the accent for a Restorable entry, the
/// theme neutral for a View-only one.
///
/// The band is the chosen tone at the accent wash's alpha in both cases,
/// so it stays translucent and its text legible in both themes; only the
/// bar is solid. The rim lightens the tone toward white so it outlines the
/// row without competing with its content. A Restorable row takes pure white
/// ink in the dark theme and black ink in the light theme, while a View-only
/// row keeps the normal ink.
pub(crate) fn highlight_colors(visuals: &egui::Visuals, restorable: bool) -> HighlightColors {
    let widgets = &visuals.widgets;
    let (tone, ink) = if restorable {
        let ink = if visuals.dark_mode {
            RESTORABLE_INK_DARK
        } else {
            RESTORABLE_INK_LIGHT
        };
        (ACCENT, ink)
    } else {
        (
            widgets.noninteractive.fg_stroke.color,
            widgets.inactive.fg_stroke.color,
        )
    };
    HighlightColors {
        tone,
        band: wash(tone),
        bar: tone,
        rim: rim(tone),
        ink,
    }
}

/// `tone` at `alpha`, in egui's stored premultiplied form.
const fn tone_at(tone: Color32, alpha: u8) -> Color32 {
    Color32::from_rgba_unmultiplied_const(tone.r(), tone.g(), tone.b(), alpha)
}

/// The row's painter confined to the scroll viewport: the row's width
/// horizontally (the scroll area does not clip horizontally) and the scroll
/// viewport vertically, so the blurred halo never reaches the divider.
fn highlight_painter(ui: &egui::Ui, row_rect: Rect) -> egui::Painter {
    let clip = Rect::from_x_y_ranges(row_rect.x_range(), ui.clip_rect().y_range());
    ui.painter().with_clip_rect(clip)
}

/// `tone` at the accent wash's alpha: the translucency every Highlight band
/// keeps, whichever tone it takes.
const fn wash(tone: Color32) -> Color32 {
    tone_at(tone, ACCENT_ALPHA)
}

/// `tone` lightened 60% toward white per channel, rounded, at the rim's alpha.
/// Derived from the tone so the accent stays the single source of purple.
const fn rim(tone: Color32) -> Color32 {
    Color32::from_rgba_unmultiplied_const(
        rim_channel(tone.r()),
        rim_channel(tone.g()),
        rim_channel(tone.b()),
        HIGHLIGHT_RIM_ALPHA,
    )
}

/// One rim channel: `channel` lightened 60% toward white, rounded to the
/// nearest byte. Kept in integer arithmetic so `rim` stays a const helper.
const fn rim_channel(channel: u8) -> u8 {
    // channel + (255 - channel) * 0.6 == (2 * channel + 765) / 5.
    let scaled = 2 * channel as u16 + 765;
    ((scaled + 2) / 5) as u8
}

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

/// A primary press inside `rect` this frame, read from the raw pointer state:
/// registering another `interact` over the rect would steal the selectable
/// text's drag-to-select sense.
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
    pub metadata_visible: bool,
    pub white_space_hints: bool,
    pub scroll_to_highlight: bool,
}

/// The Details pane's layout flags that change how it is drawn this frame.
pub(crate) struct RightPaneView {
    pub show_gutter: bool,
    pub show_inventory: bool,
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
        metadata_visible,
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
        let result_count = picker.result_count();
        let results_height = ui.available_height() - PANE_INSET;
        if result_count == 0 {
            let message = if picker.is_history_empty() {
                NO_CLIPBOARD_HISTORY
            } else {
                NO_MATCHES
            };
            let viewport = results_viewport(ui, results_height);
            paint_empty_state(ui, message, viewport);
            return None;
        }
        // Read once per frame, before any row is painted: the metadata setting
        // is global, so every row has the same slot height, and the slot is
        // what the scroll area and paging measure.
        let content_height = row_content_height(ui, metadata_visible);
        let slot_height = content_height + 2.0 * ROW_PADDING;
        // Local to the list: the gap between Entries. It must not be set on
        // the outer frame, where it would also widen the space above the
        // scroll area and move the list's frame. It is read before the rows
        // are laid out, so the window maps the viewport onto the row grid.
        ui.spacing_mut().item_spacing.y = ROW_GAP;
        let scroll = egui::ScrollArea::vertical()
            .id_salt("left_pane")
            .auto_shrink([false, false])
            .max_height(results_height)
            .content_margin(scroll_content_margin())
            .show_rows(ui, slot_height, result_count, |ui, rows| {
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
                // The one window every row prepares this frame: the row is
                // single-line and truncated, so characters past its painted
                // width could never show. Read once, before any row is
                // prepared. `ui.available_width()` here is wider than the
                // label's own width, because the row frame insets its
                // content, so the window is a safe over-approximation.
                let window_chars =
                    history_window_chars(ui.available_width(), body_char_advance(ui));
                for rank in rows {
                    let result = picker
                        .result_at(rank)
                        .expect("a rank inside the result window");
                    let highlighted = picker.highlight() == Some(rank);
                    // One prepared value per visible row, including the
                    // highlighted one, borrowed for this frame only; it never
                    // escapes the row. Only the painted window of each Entry's
                    // text is prepared.
                    let rendered = HistoryRow::new(result, white_space_hints, window_chars);
                    // The slot is the analytic height of the whole row, so the
                    // click target, the band and the next row's origin agree
                    // with what the scroll area reserved for this row.
                    let row_origin = ui.cursor().min;
                    let row_width = ui.available_width();
                    let row_rect =
                        Rect::from_min_size(row_origin, Vec2::new(row_width, slot_height));
                    let colors = highlighted
                        .then(|| highlight_colors(ui.visuals(), rendered.is_restorable()));
                    if let Some(colors) = colors {
                        let panel_fill = ui.visuals().panel_fill;
                        let painter = highlight_painter(ui, row_rect);
                        // Painted beneath the content so the aura and wash
                        // never tint the row's text, marks or metadata.
                        painter.add(egui::Shape::Rect(
                            egui::epaint::RectShape::filled(
                                row_rect,
                                HIGHLIGHT_CORNER_RADIUS,
                                tone_at(colors.tone, HIGHLIGHT_AURA_HALO_ALPHA),
                            )
                            .with_blur_width(HIGHLIGHT_AURA_HALO_BLUR),
                        ));
                        // Clear the halo's interior so the glow remains only
                        // outside the row border.
                        painter.rect_filled(row_rect, HIGHLIGHT_CORNER_RADIUS, panel_fill);
                        painter.rect_filled(row_rect, HIGHLIGHT_CORNER_RADIUS, colors.band);
                        // Wider layers first so overlapping strokes build alpha
                        // nearest the border.
                        for glow in HIGHLIGHT_AURA_GLOWS {
                            painter.rect_stroke(
                                row_rect,
                                HIGHLIGHT_CORNER_RADIUS,
                                Stroke::new(glow.width, tone_at(colors.tone, glow.alpha)),
                                StrokeKind::Inside,
                            );
                        }
                    }
                    let ink = colors.map_or_else(
                        || ui.visuals().widgets.inactive.fg_stroke.color,
                        |colors| colors.ink,
                    );
                    let (content, marks, details) =
                        left_row_parts(ui, &rendered, now, metadata_visible, ink);
                    egui::Frame::new()
                        .inner_margin(egui::Margin {
                            // The widened left inset reserves the Highlight
                            // bar, so the gap behind the bar matches the
                            // band's reserved right edge.
                            left: (PANE_INSET + HIGHLIGHT_BAR_WIDTH) as i8,
                            right: PANE_INSET as i8,
                            top: ROW_PADDING as i8,
                            bottom: ROW_PADDING as i8,
                        })
                        .show(ui, |ui| {
                            // Left-aligned, not justified: a justified layout
                            // would stretch the galley across the row. The
                            // fixed content height reserves the row's content
                            // slot.
                            ui.allocate_ui_with_layout(
                                Vec2::new(ui.available_width(), content_height),
                                egui::Layout::from_main_dir_and_cross_align(
                                    egui::Direction::TopDown,
                                    Align::LEFT,
                                ),
                                |ui| {
                                    ui.spacing_mut().item_spacing.y = 0.0;
                                    // Not selectable: a drag over History rows
                                    // selects and copies nothing.
                                    clickable_label_with_marks(
                                        ui,
                                        egui::Label::new(content)
                                            .truncate()
                                            .sense(Sense::CLICK)
                                            .halign(Align::LEFT)
                                            .show_tooltip_when_elided(false),
                                        marks,
                                        LabelSelectability::NonSelectable,
                                    );
                                    if let Some(details) = details {
                                        // Not selectable: a drag across the row
                                        // copies no metadata text. Truncated so
                                        // the line never wraps past the slot the
                                        // scroll area measured for this row.
                                        ui.add(
                                            egui::Label::new(quiet_text(details, ui))
                                                .truncate()
                                                .halign(Align::LEFT)
                                                .selectable(false),
                                        );
                                    }
                                },
                            );
                        });
                    // Registered after the frame so the full-width row, not the
                    // inset label, stays the click target.
                    let response = ui.interact(
                        row_rect,
                        ui.scope_id().with(("left_row", rank)),
                        Sense::CLICK,
                    );
                    if let Some(colors) = colors {
                        let painter = highlight_painter(ui, row_rect);
                        // Painted after the content, at the row's left edge.
                        painter.rect_filled(
                            Rect::from_min_size(
                                row_rect.min,
                                Vec2::new(HIGHLIGHT_BAR_WIDTH, row_rect.height()),
                            ),
                            HIGHLIGHT_CORNER_RADIUS,
                            colors.bar,
                        );
                        // Painted after the content as an inside stroke, so the
                        // rim outlines the row without covering its text.
                        painter.rect_stroke(
                            row_rect,
                            HIGHLIGHT_CORNER_RADIUS,
                            Stroke::new(HIGHLIGHT_RIM_WIDTH, colors.rim),
                            StrokeKind::Inside,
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

/// The History pane's results viewport: the space the row scroll area occupies,
/// excluding the right scroll content margin and the pane's bottom inset. The
/// pane frame has already removed the right pane inset and the cursor sits one
/// top inset below the pane's top edge.
fn results_viewport(ui: &egui::Ui, height: f32) -> Rect {
    Rect::from_min_size(
        ui.cursor().min,
        Vec2::new(
            ui.available_width() - scroll_content_margin().right as f32,
            height,
        ),
    )
}

/// Paints one empty-state message centred in the History pane's results
/// viewport. It replaces the row scroll area, so the empty state never grows
/// scrollable content or paints a scrollbar; the label is non-selectable and
/// carries no click or hover sense.
fn paint_empty_state(ui: &mut egui::Ui, message: &str, viewport: Rect) {
    // Justify the horizontal main axis to fill the viewport width while
    // centring on the vertical cross axis keeps the label's own height; the
    // label's centre alignment then lands its galley on the viewport centre.
    let layout = egui::Layout::left_to_right(Align::Center).with_main_justify(true);
    ui.scope_builder(
        egui::UiBuilder::new().max_rect(viewport).layout(layout),
        |ui| {
            ui.add(
                egui::Label::new(message)
                    .selectable(false)
                    .halign(Align::Center),
            );
        },
    );
    ui.advance_cursor_after_rect(viewport);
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

/// The History row's character pitch in points: one glyph's advance in Body's
/// face, which is the face both panes' text paints with. That face's bundled
/// font is monospaced, so one glyph measures the pitch; both bundled faces —
/// the regular one and the matched text's ExtraBold — advance 600/1000 em, so
/// the bold segments paint at the same pitch.
fn body_char_advance(ui: &egui::Ui) -> f32 {
    let body = TextStyle::Body.resolve(ui.style());
    let font = FontId::new(body.size, body.family);
    ui.painter()
        .fonts_mut(|fonts| fonts.glyph_width(&font, 'M'))
}

/// The height of the content one Entry's row holds, as painted: the content
/// line always, the metadata line when shown. The row frame then adds the
/// padding around it.
///
/// Both faces the content can use — regular and the matched text's bold face —
/// share one row height, so every row is the same height and the scroll area
/// can reserve its slot before any row is painted.
fn row_content_height(ui: &egui::Ui, metadata_visible: bool) -> f32 {
    let content = painted_line_height(ui, TextStyle::Body.resolve(ui.style()).size);
    if metadata_visible {
        content + painted_line_height(ui, METADATA_FONT_SIZE)
    } else {
        content
    }
}

/// Builds the two display lines separately so the second can be omitted when
/// there is no metadata. The marks follow the content line's characters.
fn left_row_parts<'a>(
    ui: &egui::Ui,
    rendered: &'a HistoryRow<'_>,
    now: RecencyTime,
    metadata_visible: bool,
    ink: Color32,
) -> (WidgetText, &'a [HintMark], Option<String>) {
    let job = left_content_job(rendered, ui, ink);
    let details = metadata_visible.then(|| rendered.metadata(now));
    (WidgetText::LayoutJob(job.into()), rendered.marks(), details)
}

/// The History pane's label from one prepared row: each segment's text with
/// its line breaks replaced by spaces, the one owned copy the layout job needs.
/// The replacement is one character for one character, so the prepared marks'
/// indices still match the painted characters. The text is only the row's
/// painted window, so the job holds a prefix rather than the whole Display text.
fn left_content_job(rendered: &HistoryRow<'_>, ui: &egui::Ui, ink: Color32) -> LayoutJob {
    let mut job = LayoutJob::default();
    for segment in rendered.segments() {
        append_styled_text(
            &mut job,
            &segment.text.replace(['\r', '\n'], " "),
            style_for_bold(segment.bold, ink),
            ui.style(),
        );
    }
    job
}

pub(crate) fn right_pane(
    ui: &mut egui::Ui,
    now: RecencyTime,
    view: RightPaneView,
    highlighted: Option<&HighlightedEntry<'_>>,
    preview: Option<PreviewDisplay<'_>>,
    line_geometry: &mut Option<LineGeometry>,
) -> Option<PaneEvent> {
    let RightPaneView {
        show_gutter,
        show_inventory,
        scroll_to_top,
    } = view;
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
        if let Some(highlighted) = highlighted {
            // The Details pane always shows its line. Not selectable: a drag
            // across the line copies no metadata text.
            ui.add(egui::Label::new(quiet_text(highlighted.metadata(now), ui)).selectable(false));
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
        area.show_viewport(ui, |ui, viewport| {
            let Some(highlighted) = highlighted else {
                return;
            };
            // The setting decides whether the gutter shows, but the gutter is
            // only for Kind Text. A non-text Entry stays unnumbered even when
            // its Display text has line breaks, such as a multi-path Files
            // copy.
            let number_lines = show_gutter && highlighted.numbers_lines();
            if number_lines {
                paint_numbered_lines(ui, highlighted, line_geometry, viewport);
            } else {
                paint_unnumbered_lines(ui, highlighted, line_geometry, viewport);
            }
            if let Some(preview) = preview {
                paint_preview(ui, preview);
            }
            // The inventory sits inside the same scroll area, after the
            // Display text. Not selectable: a drag across it copies no
            // inventory text. Empty when the setting hides it, so the block
            // and its gap both drop out.
            let inventory = if show_inventory {
                highlighted.inventory()
            } else {
                Vec::new()
            };
            if !inventory.is_empty() {
                // One gap before the block, so it does not read as another
                // line of the content above it.
                ui.add_space(PANE_INSET);
                paint_inventory(ui, &inventory);
            }
            if !highlighted.is_restorable() {
                // After the inventory, inside the same scroll area. Not
                // selectable, like the inventory and the metadata line. Its
                // own gap keeps it clear of whatever precedes it.
                ui.add_space(PANE_INSET);
                ui.add(
                    egui::Label::new(quiet_text(VIEW_ONLY_EXPLANATION.to_owned(), ui))
                        .selectable(false),
                );
            }
        });
    });
    pressed_inside(ui.ctx(), drawn.response.rect).then_some(PaneEvent::PanePressed)
}

/// Paints the image slot below the Display text: either the fitted image or
/// the quiet placeholder explaining why none could be shown.
fn paint_preview(ui: &mut egui::Ui, preview: PreviewDisplay<'_>) {
    ui.add_space(PANE_INSET);
    match preview {
        PreviewDisplay::Image(texture) => {
            let ppp = ui.ctx().pixels_per_point();
            let max_size = egui::Vec2::new(ui.available_width(), ui.available_height());
            ui.add(
                egui::Image::from_texture(texture)
                    .fit_to_original_size(1.0 / ppp)
                    .max_size(max_size),
            );
        }
        PreviewDisplay::Placeholder(reason) => {
            let message = match reason {
                UnavailableReason::DecodeFailed => IMAGE_PREVIEW_UNAVAILABLE,
                UnavailableReason::LimitRejected => IMAGE_TOO_LARGE_TO_PREVIEW,
            };
            ui.add(egui::Label::new(quiet_text(message.to_owned(), ui)).selectable(false));
        }
    }
}

/// The text geometry shared by both text modes: the Line model at the width
/// the text wraps in, set up for the Highlighted entry and kept between
/// frames so only painted lines are measured.
fn line_geometry_at<'a>(
    ui: &egui::Ui,
    highlighted: &HighlightedEntry<'_>,
    line_geometry: &'a mut Option<LineGeometry>,
    width: f32,
) -> &'a mut LineGeometry {
    let metrics = LineMetrics {
        width,
        row_height: painted_line_height(ui, TextStyle::Body.resolve(ui.style()).size),
        char_advance: body_char_advance(ui),
    };
    let geometry =
        LineGeometry::in_slot(line_geometry, highlighted.id(), highlighted.text(), metrics);
    debug_assert_eq!(
        geometry.line_count(),
        highlighted.line_count(),
        "the line model and the Entry's cached Line count agree"
    );
    geometry
}

/// Paints the visible Logical-line window: from the line under the viewport's
/// top edge, on until the rows reach its bottom, with the heights above and
/// below reserved so the scroll area still spans the whole text. Painting each
/// line through `paint_line` keeps the numbered and unnumbered modes on one
/// window; each painted height replaces its estimate for the next frame.
fn paint_line_window(
    ui: &mut egui::Ui,
    highlighted: &HighlightedEntry<'_>,
    geometry: &mut LineGeometry,
    viewport: Rect,
    mut paint_line: impl FnMut(&mut egui::Ui, usize, &RenderedLine<'_>),
) {
    let content_top = ui.cursor().top();
    let mut line = geometry.first_line(viewport.min.y);
    ui.add_space(geometry.offset_of(line));
    // Paint until the rows reach the viewport's bottom, rather than trusting
    // an end computed from estimates: a line whose actual height exceeds its
    // estimate then overpaints (clipped) instead of leaving a blank band. The
    // loop is bounded by the viewport's height in rows, plus one for the line
    // that straddles the bottom edge.
    while line < highlighted.line_count() && ui.cursor().top() - content_top < viewport.max.y {
        let prepared = highlighted.line(geometry.index(), line);
        let top = ui.cursor().top();
        paint_line(ui, line, &prepared);
        geometry.record(line, ui.cursor().top() - top);
        line += 1;
    }
    let painted = ui.cursor().top() - content_top;
    let below = (geometry.total() - painted).max(0.0);
    // `add_space` advances the cursor and grows the scroll area's content, so
    // the reserved remainder keeps the extent covering every unpainted line.
    ui.add_space(below);
}

/// Paints the numbered Display text's visible window, one gutter cell and one
/// wrapping line per row. The gutter's digit width comes from the Entry's
/// cached Line count, so it numbers the whole Entry, not just the window.
fn paint_numbered_lines(
    ui: &mut egui::Ui,
    highlighted: &HighlightedEntry<'_>,
    line_geometry: &mut Option<LineGeometry>,
    viewport: Rect,
) {
    // The digits' face is the one the content's font selection resolves to,
    // so the column width and the cell height fit the face actually painted.
    let number_font = FontSelection::Default.resolve(ui.style());
    let gutter = gutter_width(
        ui,
        gutter_digit_count(highlighted.line_count()),
        &number_font,
    );
    let cell_height = line_height(ui, number_font.size);
    let text_width = (ui.available_width() - gutter - GUTTER_GAP).max(0.0);
    let geometry = line_geometry_at(ui, highlighted, line_geometry, text_width);
    paint_line_window(ui, highlighted, geometry, viewport, |ui, index, line| {
        numbered_line(ui, index + 1, gutter, cell_height, line);
    });
}

/// Paints the unnumbered Display text's visible window. While the model says
/// the whole text fits the viewport, it stays one label over the entire
/// Display text, exactly as before; otherwise only the visible Logical lines
/// are prepared, one wrapping label each, and the unpainted lines are reserved
/// by space.
fn paint_unnumbered_lines(
    ui: &mut egui::Ui,
    highlighted: &HighlightedEntry<'_>,
    line_geometry: &mut Option<LineGeometry>,
    viewport: Rect,
) {
    let geometry = line_geometry_at(ui, highlighted, line_geometry, ui.available_width());
    if geometry.first_line(viewport.min.y) == 0 && geometry.total() <= viewport.max.y {
        let rendered = highlighted.rendered();
        let (text, marks) = rich_text(ui, &rendered);
        clickable_label_with_marks(
            ui,
            egui::Label::new(text).wrap(),
            marks,
            LabelSelectability::Selectable,
        );
        return;
    }
    paint_line_window(ui, highlighted, geometry, viewport, |ui, _, line| {
        unnumbered_line(ui, line);
    });
}

/// The column measurements one inventory row needs: the label column, the
/// size column, and the one-space gap between columns. The state column's
/// width is measured only to bound the label column; its left edge follows
/// the size column.
struct InventoryColumns {
    /// The label column's width: the Entry's widest label, capped so the row
    /// still fits and an over-wide label wraps.
    label: f32,
    /// The size column's width: the Entry's widest size string, unwrapped.
    size: f32,
    /// The advance of one space in the quiet face, the exact gap between
    /// columns.
    gap: f32,
}

impl InventoryColumns {
    /// Measures `rows` against `available_width`. The size and state columns
    /// take their widest string measured unwrapped, so `size unknown`
    /// participates; the label column then takes the width left over, never
    /// below one space's advance, so a label that does not fit wraps instead
    /// of crossing into the size column.
    fn measure(ui: &egui::Ui, rows: &[InventoryRow], available_width: f32, font: &FontId) -> Self {
        let gap = space_advance(ui, font);
        let size = widest_unwrapped(ui, font, rows.iter().map(|row| row.size.as_str()));
        let state = widest_unwrapped(ui, font, rows.iter().map(|row| row.state.as_str()));
        let cap = (available_width - size - state - 2.0 * gap).max(gap);
        let label = widest_unwrapped(ui, font, rows.iter().map(|row| row.label.as_str())).min(cap);
        Self { label, size, gap }
    }
}

/// The face and ink the pane's secondary text paints in: the Body family at the
/// metadata size, in the quiet text colour. The metadata line, the inventory
/// columns and the View-only explanation share it, so measured columns land on
/// the glyphs actually painted.
fn quiet_face(ui: &egui::Ui) -> (FontId, Color32) {
    let font = FontId::new(
        METADATA_FONT_SIZE,
        TextStyle::Body.resolve(ui.style()).family,
    );
    (font, ui.visuals().weak_text_color())
}

/// One space's advance in `font`: the separator between inventory columns.
fn space_advance(ui: &egui::Ui, font: &FontId) -> f32 {
    ui.painter().fonts_mut(|fonts| fonts.glyph_width(font, ' '))
}

/// The widest of `texts` laid out on one line in `font`, with no wrapping, so
/// a string takes its full painted width whatever the column it lands in.
fn widest_unwrapped<'a>(ui: &egui::Ui, font: &FontId, texts: impl Iterator<Item = &'a str>) -> f32 {
    texts
        .map(|text| {
            ui.painter()
                .layout_no_wrap(text.to_owned(), font.clone(), Color32::PLACEHOLDER)
                .size()
                .x
        })
        .fold(0.0, f32::max)
}

/// Paints one Entry's inventory as three aligned columns, one row per recorded
/// Representation. The label may wrap inside its column; the size and state
/// stay on the row's first visual line. Painted, not labelled: the inventory
/// is never selectable.
fn paint_inventory(ui: &mut egui::Ui, rows: &[InventoryRow]) {
    let (font, color) = quiet_face(ui);
    let columns = InventoryColumns::measure(ui, rows, ui.available_width(), &font);
    let size_left = columns.label + columns.gap;
    let state_left = size_left + columns.size + columns.gap;
    for row in rows {
        let mut job = LayoutJob::simple(row.label.clone(), font.clone(), color, columns.label);
        // A Format label may have no spaces, so a break must be allowed
        // anywhere for it to wrap inside its column.
        job.wrap.break_anywhere = true;
        let label = ui.painter().layout_job(job);
        let size = ui
            .painter()
            .layout_no_wrap(row.size.clone(), font.clone(), color);
        let state = ui
            .painter()
            .layout_no_wrap(row.state.clone(), font.clone(), color);
        // A wrapped label sets the row's height; the size and state keep the
        // first line's top.
        let height = label.size().y.max(size.size().y).max(state.size().y);
        let (slot, _) =
            ui.allocate_exact_size(Vec2::new(ui.available_width(), height), Sense::hover());
        let origin = slot.min;
        ui.painter().galley(origin, label, color);
        ui.painter()
            .galley(origin + Vec2::new(size_left, 0.0), size, color);
        ui.painter()
            .galley(origin + Vec2::new(state_left, 0.0), state, color);
    }
}

/// One numbered Logical line: a top-aligned gutter cell, then the line's text,
/// which wraps in the rest of the row. Only the line's first visual row has a
/// number. The line's label carries its own white-space hints, painted over
/// its text; the gutter number stays painted text, part of no label.
fn numbered_line(
    ui: &mut egui::Ui,
    number: usize,
    gutter: f32,
    cell_height: f32,
    line: &RenderedLine<'_>,
) {
    let number_color = ui.visuals().weak_text_color();
    ui.horizontal_top(|ui| {
        ui.spacing_mut().item_spacing.x = 0.0;
        let (cell, _) = ui.allocate_exact_size(Vec2::new(gutter, cell_height), Sense::hover());
        paint_gutter_number(ui, &number.to_string(), number_color, cell);
        ui.add_space(GUTTER_GAP);
        unnumbered_line(ui, line);
    });
}

/// One Logical line as a wrapping label carrying its own White-space hint
/// marks. Both text modes paint a line through it, so their inking and marks
/// cannot drift.
fn unnumbered_line(ui: &mut egui::Ui, line: &RenderedLine<'_>) {
    let color = ui.visuals().widgets.inactive.fg_stroke.color;
    let text = WidgetText::LayoutJob(content_job(line.segments(), ui, color).into());
    clickable_label_with_marks(
        ui,
        egui::Label::new(text).wrap(),
        line.marks(),
        LabelSelectability::Selectable,
    );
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
fn rich_text<'a>(ui: &egui::Ui, rendered: &'a RenderedEntry<'_>) -> (WidgetText, &'a [HintMark]) {
    let color = ui.visuals().widgets.inactive.fg_stroke.color;
    let job = content_job(rendered.segments(), ui, color);
    (WidgetText::LayoutJob(job.into()), rendered.marks())
}

/// Secondary pane text is quieter than the content it accompanies: the Entry
/// metadata line, the Representation inventory and the View-only explanation.
/// The inventory measures and paints through the same `quiet_face`, so its
/// columns line up with the glyphs. Keeping this style in one place leaves
/// every content section at Body 13 px.
fn quiet_text(text: String, ui: &egui::Ui) -> RichText {
    let (font, color) = quiet_face(ui);
    RichText::new(text).font(font).color(color)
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

/// The ink one segment takes. Only boldness matters: a hint never changed a
/// segment's style, so both panes' prepared segments share this one decision.
fn style_for_bold(bold: bool, foreground: Color32) -> SegmentStyle {
    let (color, chip) = if bold {
        (MATCH_INK, Some(MATCH_CHIP))
    } else {
        (foreground, None)
    };
    SegmentStyle { bold, color, chip }
}

/// Shared content styling: matches are green chips, plain text keeps the
/// pane's foreground, and bold keeps the bundled face at Body size. Hint marks
/// get no style here; the History row paints them over the text.
fn content_job(segments: &[PreparedSegment<'_>], ui: &egui::Ui, foreground: Color32) -> LayoutJob {
    let mut job = LayoutJob::default();
    for segment in segments {
        let style = style_for_bold(segment.bold, foreground);
        append_styled_text(&mut job, segment.text, style, ui.style());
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

pub(crate) fn pill_width(label: &str) -> f32 {
    label.chars().count() as f32 * 6.5 + 14.0
}

/// Paints the divider (or the edge grip) and reports its gesture.
pub(crate) fn pane_grip(
    ui: &mut egui::Ui,
    area: Rect,
    layout: PaneLayout,
    active_grip: Option<Grip>,
) -> Option<PaneGesture> {
    if layout.right_visible {
        divider(ui, area, layout.left, active_grip)
    } else {
        edge_grip(ui, area, active_grip)
    }
}

/// The visible grip handle shared by the divider and the collapsed-details edge.
const GRIP_SIZE: Vec2 = Vec2::new(6.0, 26.0);
/// The corner rounding of both grip handles.
const GRIP_CORNER_RADIUS: f32 = 3.0;

fn grip_rect(centre: egui::Pos2) -> Rect {
    Rect::from_center_size(centre, GRIP_SIZE)
}

/// Paints a grip handle, Accent only while it is hovered or its drag is active.
fn paint_grip(ui: &egui::Ui, grip: Rect, highlighted: bool) {
    let neutral = ui.visuals().widgets.noninteractive.bg_stroke.color;
    ui.painter().rect_filled(
        grip,
        GRIP_CORNER_RADIUS,
        if highlighted { ACCENT } else { neutral },
    );
}

/// Gives a grip handle the horizontal resize cursor, which egui applies only
/// while it is hovered or dragged.
fn with_grip_cursor(response: egui::Response) -> egui::Response {
    response.on_hover_and_drag_cursor(egui::CursorIcon::ResizeHorizontal)
}

fn divider(
    ui: &mut egui::Ui,
    area: Rect,
    left_width: f32,
    active_grip: Option<Grip>,
) -> Option<PaneGesture> {
    let x = area.left() + left_width;
    let grip = grip_rect(egui::pos2(x, area.center().y));
    // An edge-grip drag that restores the Details pane switches to this handle
    // mid-drag; keeping the edge grip's id and gestures lets egui keep routing
    // the drag and its release to the handle that started it.
    let edge_drag = active_grip == Some(Grip::Edge);
    let id = if edge_drag {
        ui.scope_id().with("edge_grip")
    } else {
        ui.scope_id().with("divider")
    };
    let response = ui.interact(grip, id, Sense::click_and_drag());
    let response = with_grip_cursor(response);
    let highlighted = response.hovered() || active_grip.is_some();
    // The line is painted decoration in every state; only the handle responds.
    ui.painter().line_segment(
        [egui::pos2(x, area.top()), egui::pos2(x, area.bottom())],
        Stroke::new(1.0, ui.visuals().widgets.noninteractive.bg_stroke.color),
    );
    paint_grip(ui, grip, highlighted);
    let grip_kind = if edge_drag { Grip::Edge } else { Grip::Divider };
    gesture(&response, grip_kind, ui, area)
}

fn edge_grip(ui: &mut egui::Ui, area: Rect, active_grip: Option<Grip>) -> Option<PaneGesture> {
    let grip = grip_rect(egui::pos2(area.right() - 3.0, area.center().y));
    let response = ui.interact(
        grip,
        ui.scope_id().with("edge_grip"),
        Sense::click_and_drag(),
    );
    let response = with_grip_cursor(response);
    let highlighted = response.hovered() || active_grip == Some(Grip::Edge);
    paint_grip(ui, grip, highlighted);
    gesture(&response, Grip::Edge, ui, area)
}

fn gesture(
    response: &egui::Response,
    grip: Grip,
    ui: &egui::Ui,
    area: Rect,
) -> Option<PaneGesture> {
    if response.double_clicked() {
        Some(PaneGesture::DoubleClick(grip))
    } else if response.drag_started() {
        Some(PaneGesture::DragStart(grip))
    } else if response.dragged() {
        let pointer_x = ui
            .ctx()
            .input(|input| input.pointer.latest_pos().map(|position| position.x))
            .unwrap_or(area.right());
        Some(PaneGesture::Drag(grip, pointer_x))
    } else if response.drag_stopped() {
        Some(PaneGesture::DragEnd(grip))
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use eframe::egui::{Color32, Style, text::LayoutJob};

    use super::{MATCH_CHIP, SegmentStyle, append_styled_text, style_for_bold};

    #[test]
    fn an_unmatched_hint_keeps_the_foreground_without_a_chip() {
        assert_eq!(
            style_for_bold(false, Color32::WHITE),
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
            style_for_bold(true, Color32::WHITE),
            &Style::default(),
        );
        assert!(
            !job.sections.is_empty(),
            "a matched segment lays out at least one section"
        );
        for section in &job.sections {
            assert_eq!(section.format.background, MATCH_CHIP);
            // egui grows a section's background by this much on every side of
            // the glyph cells; any growth bleeds past the Match into rows and
            // spaces.
            assert_eq!(section.format.expand_bg, 0.0);
        }
    }
}
