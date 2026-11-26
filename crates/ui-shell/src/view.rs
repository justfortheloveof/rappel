//! Rendering of the normal view. Widgets read core values and hold no policy.

use eframe::egui::{self, Color32, Id, Rect, Sense, Stroke, StrokeKind, Vec2};
use rappel_core::{Entry, Filter, FilterResult, History, LeftPaneMetadata, RecencyTime};

use crate::format::{age, char_count};
use crate::{ACCENT, FILTER_ROW_HEIGHT, GEAR_SIZE};

const EMPTY_LEFT: &str = "No matches";
const EMPTY_RIGHT: &str = "No entry selected";

/// The only place the mode's name appears; it is not a live mode indicator.
pub(crate) const FILTER_PLACEHOLDER: &str = "Filter… (fuzzy)";

pub(crate) fn filter_row(ui: &mut egui::Ui, query: &mut String, filter_id: Id, gear_id: Id) {
    ui.horizontal(|ui| {
        let spacing = ui.spacing().item_spacing.x;
        let width = (ui.available_width() - GEAR_SIZE - spacing).max(0.0);
        let focused = ui.memory(|memory| memory.has_focus(filter_id));
        let stroke = if focused {
            Stroke::new(2.0, ACCENT)
        } else {
            Stroke::NONE
        };
        let frame = egui::Frame::new()
            .fill(ui.visuals().widgets.inactive.weak_bg_fill)
            .inner_margin(egui::Margin::symmetric(6, 4))
            .corner_radius(4.0)
            .stroke(stroke);
        ui.add_sized(
            [width, FILTER_ROW_HEIGHT],
            egui::TextEdit::singleline(query)
                .id(filter_id)
                .hint_text(FILTER_PLACEHOLDER)
                .frame(frame)
                .event_filter(egui::EventFilter {
                    tab: true,
                    horizontal_arrows: true,
                    vertical_arrows: true,
                    escape: true,
                }),
        );
        gear(ui, gear_id);
    });
}

/// A borderless monochrome outline gear with a translucent accent hover fill.
fn gear(ui: &mut egui::Ui, id: Id) {
    let allocation = ui.allocate_rect(
        Rect::from_center_size(
            ui.cursor().min + Vec2::splat(GEAR_SIZE / 2.0),
            Vec2::splat(GEAR_SIZE),
        ),
        Sense::hover(),
    );
    let response = ui.interact(allocation.rect, id, Sense::click());
    let painter = ui.painter();
    if response.hovered() {
        painter.rect_filled(allocation.rect, 4.0, accent_fill());
    }

    let center = allocation.rect.center();
    let radius = 4.0;
    let stroke = Stroke::new(1.4, ACCENT);
    painter.circle_stroke(center, radius, stroke);
    for tooth in 0..8 {
        let angle = tooth as f32 * std::f32::consts::TAU / 8.0;
        let direction = Vec2::new(angle.cos(), angle.sin());
        painter.line_segment(
            [
                center + direction * (radius + 1.0),
                center + direction * (radius + 4.0),
            ],
            stroke,
        );
    }
    if response.has_focus() {
        painter.rect_stroke(
            allocation.rect,
            4.0,
            Stroke::new(2.0, ACCENT),
            StrokeKind::Middle,
        );
    }
}

pub(crate) fn left_pane(
    ui: &mut egui::Ui,
    filter: &Filter,
    history: &History,
    now: RecencyTime,
    metadata: LeftPaneMetadata,
) {
    if filter.results().is_empty() {
        ui.label(EMPTY_LEFT);
        return;
    }

    let row_height = ui.spacing().interact_size.y;
    egui::ScrollArea::vertical()
        .id_salt("left_pane")
        .auto_shrink([false, false])
        .show(ui, |ui| {
            for (rank, result) in filter.results().iter().enumerate() {
                let (rect, _) = ui.allocate_exact_size(
                    Vec2::new(ui.available_width(), row_height),
                    Sense::hover(),
                );
                if filter.highlight() == Some(rank) {
                    ui.painter().rect_filled(rect, 3.0, accent_fill());
                }
                let entry = &history.entries()[result.entry_index()];
                ui.put(
                    rect,
                    egui::Label::new(left_label(filter, result, entry, now, metadata)).truncate(),
                );
            }
        });
}

fn left_label(
    filter: &Filter,
    result: &FilterResult,
    entry: &Entry,
    now: RecencyTime,
    metadata: LeftPaneMetadata,
) -> String {
    let text = single_line(filter.text(result));
    let show_age = matches!(metadata, LeftPaneMetadata::Age | LeftPaneMetadata::Both);
    let show_count = matches!(
        metadata,
        LeftPaneMetadata::CharCount | LeftPaneMetadata::Both
    );
    if !show_age && !show_count {
        return text;
    }
    let mut details = Vec::new();
    if show_age {
        details.push(age(elapsed(now, entry)));
    }
    if show_count {
        details.push(format!("{} chars", char_count(entry.text())));
    }
    format!("[{}] {text}", details.join(" · "))
}

pub(crate) fn right_pane(ui: &mut egui::Ui, filter: &Filter, history: &History, now: RecencyTime) {
    let Some(result) = filter.highlighted() else {
        ui.label(EMPTY_RIGHT);
        return;
    };
    let entry = &history.entries()[result.entry_index()];
    ui.label(format!(
        "{} · {} chars",
        age(elapsed(now, entry)),
        char_count(entry.text())
    ));
    egui::ScrollArea::vertical()
        .id_salt("right_pane")
        .auto_shrink([false, false])
        .show(ui, |ui| {
            ui.add(egui::Label::new(filter.text(result)).wrap());
        });
}

fn elapsed(now: RecencyTime, entry: &Entry) -> std::time::Duration {
    now.get().saturating_sub(entry.recency().get())
}

fn single_line(text: &str) -> String {
    text.replace(['\r', '\n'], " ")
}

/// Paints over the cell boundary; the strip itself reserves no width for it.
pub(crate) fn draw_divider(ui: &mut egui::Ui, area: Rect, left_width: f32) {
    let x = area.left() + left_width;
    let rect = Rect::from_x_y_ranges(
        (x - 4.0)..=(x + 4.0),
        (area.center().y - 18.0)..=(area.center().y + 18.0),
    );
    let hovered = ui
        .interact(rect, ui.scope_id().with("divider"), Sense::hover())
        .hovered();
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
            accent_fill()
        } else {
            ui.visuals().widgets.noninteractive.bg_fill
        },
    );
}

fn accent_fill() -> Color32 {
    Color32::from_rgba_unmultiplied(0x78, 0x50, 0xef, 64)
}
