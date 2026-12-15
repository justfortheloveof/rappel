//! Clickable labels that paint whitespace hint marks over their laid-out text.

use eframe::egui::{
    self, Align2, FontFamily, FontId, Pos2, Rect, Role, Stroke, TextStyle, WidgetInfo,
    epaint::TextShape,
    pos2,
    text::{CCursor, Galley},
    text_selection::LabelSelectionState,
};

use crate::format::{HintMark, TAB_HINT_GLYPH, marks_within};

/// Whether a marked label's text can be selected.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum LabelSelectability {
    Selectable,
    NonSelectable,
}

/// Shows a clickable `label` the way `egui::Label` does, then paints `marks` over its galley.
/// The text colour follows the clickable label's rule, as in `egui::Label`. It reaches only the
/// underline, because every marked section carries its own colour. The elided-text tooltip is
/// not drawn, so `show_tooltip_when_elided` has no effect here. The History row, the one marked
/// label that truncates, still sets it to false. `selectability` is set on the label itself as
/// well as choosing the paint path, so it overrides the global label-selectable style. A
/// selectable label handles text selection exactly as in `egui::Label`; a non-selectable label
/// paints directly without selection. Re-check this against `egui::Label::ui` when egui is
/// upgraded.
pub(crate) fn clickable_label_with_marks(
    ui: &mut egui::Ui,
    label: egui::Label,
    marks: &[HintMark],
    selectability: LabelSelectability,
) {
    let selectable = selectability == LabelSelectability::Selectable;
    let (galley_pos, galley, response) = label.selectable(selectable).layout_in_ui(ui);
    response.widget_info(|| WidgetInfo::labeled(Role::Label, ui.is_enabled(), galley.text()));
    if ui.is_rect_visible(response.rect) {
        let text_color = ui.style().interact(&response).text_color();
        let underline = if response.has_focus() || response.highlighted() {
            Stroke::new(1.0, text_color)
        } else {
            Stroke::NONE
        };
        if selectable {
            LabelSelectionState::label_text_selection(
                ui,
                &response,
                galley_pos,
                galley.clone(),
                text_color,
                underline,
            );
        } else {
            ui.painter().add(
                TextShape::new(galley_pos, galley.clone(), text_color).with_underline(underline),
            );
        }
        paint_marks(ui, galley_pos, &galley, marks);
    }
}

/// Paints each mark whose character is still shown, after the text so it sits
/// on any match chip. A tab's mark sits at its cell's left edge, and other
/// whitespace's mark is centred in its cell.
fn paint_marks(ui: &egui::Ui, galley_pos: Pos2, galley: &Galley, marks: &[HintMark]) {
    let font = FontId::new(
        TextStyle::Body.resolve(ui.style()).size,
        FontFamily::Proportional,
    );
    let color = ui.visuals().weak_text_color();
    for mark in marks_within(marks, visible_chars(galley)) {
        let cell = char_cell(galley, galley_pos, mark.index);
        let (pos, anchor) = if mark.glyph == TAB_HINT_GLYPH {
            (cell.left_center(), Align2::LEFT_CENTER)
        } else {
            (cell.center(), Align2::CENTER_CENTER)
        };
        ui.painter()
            .text(pos, anchor, mark.glyph, font.clone(), color);
    }
}

/// The source characters a galley shows. An elided galley's last row ends in the
/// overflow glyph, which is not a source character; only the History row elides.
/// The plain count is exact for the Details pane's wrapped text too, because
/// `end` counts newlines.
fn visible_chars(galley: &Galley) -> usize {
    if !galley.elided {
        return galley.end().index.into();
    }
    let kept: usize = galley
        .rows
        .iter()
        .map(|placed| usize::from(placed.row.char_count_excluding_newline()))
        .sum();
    kept.saturating_sub(usize::from(galley.job.wrap.overflow_character.is_some()))
}

/// The screen rect of the character at `index`, from its left edge to the left
/// edge of the next character, within the row the character sits on. The last
/// character of a wrapped row ends at that row's end.
fn char_cell(galley: &Galley, galley_pos: Pos2, index: usize) -> Rect {
    let start = galley.pos_from_cursor(CCursor {
        index: index.into(),
        prefer_next_row: true,
    });
    let end = galley.pos_from_cursor(CCursor {
        index: (index + 1).into(),
        prefer_next_row: false,
    });
    Rect::from_min_max(
        pos2(start.left(), start.top()),
        pos2(end.left(), start.bottom()),
    )
    .translate(galley_pos.to_vec2())
}
