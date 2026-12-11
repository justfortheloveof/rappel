//! Rendering of the full-window settings view. Widgets only report intents;
//! core values, validation and persistence belong to the shell.

use eframe::egui::{
    self, Align2, Color32, FontFamily, FontId, Id, Rect, RichText, Sense, Stroke, StrokeKind, Vec2,
};
use rappel_core::{
    ClearFilterField, FilterMode, Keybind, KeybindRegistration, LeftPaneMetadata, Settings,
    WhiteSpaceHints,
};

use crate::settings_form::{NumberField, SIZE_BUDGET_DECIMALS, SettingsForm};
use crate::view::{PANE_INSET, pill_width};
use crate::{ACCENT, BOLD_FONT_NAME, FILTER_ROW_HEIGHT, accent_fill, scroll_content_margin};

const CAPTURE_PLACEHOLDER: &str = "Press a key combination…";
const NUMBER_FIELD_WIDTH: f32 = 92.0;
const INLINE_GAP: f32 = 4.0;
const VALIDATION_FONT_SIZE: f32 = 11.0;
const BUTTON_HEIGHT: f32 = 24.0;
const BUTTON_CORNER_RADIUS: f32 = 4.0;
const BUTTON_FONT_SIZE: f32 = 12.0;
const BUTTON_CHAR_WIDTH: f32 = 7.0;
const BUTTON_PADDING: f32 = 20.0;
const BUTTON_OUTLINE_WIDTH: f32 = 1.0;
const BUTTON_FOCUS_MARGIN: f32 = 2.0;
const BUTTON_FOCUS_WIDTH: f32 = 2.0;
// The height of a pill row. A header title that shares its row with pills
// takes the same height, so the two keep one centre line.
const PILL_HEIGHT: f32 = 20.0;
// The active segment's fill sits this far inside its cell, clear of the
// container's outline.
const SEGMENT_INSET: f32 = 2.0;
// Must stay the Filter row's height: both screens share one panel margin and
// draw their top band first, so the Done button centers on the gear only while
// the two bands are equal tall.
const HEADER_HEIGHT: f32 = FILTER_ROW_HEIGHT;
const HEADER_FONT_SIZE: f32 = 20.0;
// The air above a section header. It lives inside the header row because a
// spacer row cannot be shorter than the grid's 20 px minimum row height.
const SECTION_HEADER_PAD: f32 = 10.0;

/// An intent reported by a settings widget; never a state change itself.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum SettingsEvent {
    Done,
    RestoreDefaults,
    Number(NumberField),
    Metadata(LeftPaneMetadata),
    RightPane(bool),
    RightPaneLineNumbers(bool),
    FilterMode(FilterMode),
    ClearFilterField(ClearFilterField),
    WhiteSpaceHints(WhiteSpaceHints),
    StartCapture,
}

/// Everything the view needs for one frame, grouped to keep render calls short.
pub(crate) struct SettingsView<'a> {
    pub form: &'a mut SettingsForm,
    pub settings: &'a Settings,
    pub keybind: &'a Keybind,
    pub keybind_registration: KeybindRegistration,
    pub capturing: bool,
    pub right_visible: bool,
}

pub(crate) fn show(ui: &mut egui::Ui, view: SettingsView<'_>) -> Vec<SettingsEvent> {
    // The form's text is not reading material: nothing on this screen selects,
    // unlike the History and Details panes. The flag only governs labels, so
    // the number fields still select their digits while editing.
    ui.style_mut().interaction.selectable_labels = false;
    let mut events = Vec::new();
    header(ui, &mut events);
    // The top inset the panes keep below the filter row, so both screens start
    // their content the same distance from their band.
    ui.add_space(PANE_INSET);
    egui::ScrollArea::vertical()
        .id_salt("rappel_settings_form")
        .auto_shrink([false, false])
        .content_margin(form_content_margin())
        .show(ui, |ui| {
            egui::Grid::new("rappel_settings_grid")
                .num_columns(2)
                .striped(false)
                .spacing(Vec2::new(8.0, 8.0))
                .show(ui, |ui| {
                    ui.label(RichText::new("Global Keybind").strong());
                    keybind_field(
                        ui,
                        view.keybind,
                        view.keybind_registration,
                        view.capturing,
                        &mut events,
                    );
                    ui.end_row();

                    section_header(ui, "Display", |_| {});

                    ui.label("Left-Pane Metadata");
                    if let Some(metadata) = left_pane_metadata_selector(
                        ui,
                        Id::unique("rappel_settings_metadata"),
                        view.settings.left_pane_metadata,
                    ) {
                        events.push(SettingsEvent::Metadata(metadata));
                    }
                    ui.end_row();

                    number(
                        ui,
                        view.form,
                        NumberField::LeftPanePercent,
                        "%",
                        &mut events,
                    );
                    ui.end_row();

                    ui.label("Right-Pane Visibility");
                    if let Some(visible) = segmented_selector(
                        ui,
                        Id::unique("rappel_settings_right_pane"),
                        &[(true, "Visible"), (false, "Hidden")],
                        view.right_visible,
                    ) {
                        events.push(SettingsEvent::RightPane(visible));
                    }
                    ui.end_row();

                    ui.label("Right-Pane Line Numbers");
                    if let Some(visible) = segmented_selector(
                        ui,
                        Id::unique("rappel_settings_right_pane_line_numbers"),
                        &[(true, "Visible"), (false, "Hidden")],
                        view.settings.right_pane_line_numbers,
                    ) {
                        events.push(SettingsEvent::RightPaneLineNumbers(visible));
                    }
                    ui.end_row();

                    ui.label("White-space hints");
                    if let Some(hints) = segmented_selector(
                        ui,
                        Id::unique("rappel_settings_white_space_hints"),
                        &[
                            (WhiteSpaceHints::Visible, "Visible"),
                            (WhiteSpaceHints::Hidden, "Hidden"),
                        ],
                        view.settings.white_space_hints,
                    ) {
                        events.push(SettingsEvent::WhiteSpaceHints(hints));
                    }
                    ui.end_row();

                    number(ui, view.form, NumberField::WindowWidth, "px", &mut events);
                    ui.end_row();
                    number(ui, view.form, NumberField::WindowHeight, "px", &mut events);
                    ui.end_row();

                    section_header(ui, "Filtering", |ui| {
                        if let Some(mode) = segmented_selector(
                            ui,
                            Id::unique("rappel_settings_filter_mode"),
                            &[
                                (FilterMode::Fuzzy, "Fuzzy"),
                                (FilterMode::Substring, "Substring"),
                            ],
                            view.settings.filter_mode,
                        ) {
                            events.push(SettingsEvent::FilterMode(mode));
                        }
                    });

                    ui.label("Clear Filter Field");
                    if let Some(choice) = segmented_selector(
                        ui,
                        Id::unique("rappel_settings_clear_filter_field"),
                        &[
                            (ClearFilterField::Always, "Always"),
                            (ClearFilterField::OnSelection, "On Selection"),
                        ],
                        view.settings.clear_filter_field,
                    ) {
                        events.push(SettingsEvent::ClearFilterField(choice));
                    }
                    ui.end_row();

                    section_header(ui, "History Limits", |_| {});

                    number(ui, view.form, NumberField::MaxEntries, "", &mut events);
                    ui.end_row();
                    number(
                        ui,
                        view.form,
                        NumberField::SizeBudgetMib,
                        "MiB",
                        &mut events,
                    );
                    ui.end_row();
                    number(
                        ui,
                        view.form,
                        NumberField::AgeWindowDays,
                        "days",
                        &mut events,
                    );
                    ui.end_row();

                    spacer_row(ui, 10.0);
                    let restore_label = "Restore defaults";
                    if outlined_button(ui, Id::unique("rappel_settings_defaults"), restore_label)
                        .clicked()
                    {
                        events.push(SettingsEvent::RestoreDefaults);
                    }
                    ui.end_row();
                });
        });
    events
}

/// The full-width band above the form: the screen title and the Done button.
fn header(ui: &mut egui::Ui, events: &mut Vec<SettingsEvent>) {
    let rect = Rect::from_min_size(
        ui.cursor().min,
        Vec2::new(ui.available_width(), HEADER_HEIGHT),
    );
    ui.scope(|ui| {
        // The scope keeps the form's own layout free; the band owns its rect.
        ui.set_max_size(rect.size());
        // Cross-centred: the band is the Filter row's height, so the title and
        // the Done button must sit on its middle line.
        ui.horizontal_centered(|ui| {
            ui.label(
                RichText::new("Rappel Settings")
                    .font(FontId::new(
                        HEADER_FONT_SIZE,
                        FontFamily::Name(BOLD_FONT_NAME.into()),
                    ))
                    .color(ACCENT),
            );
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if primary_button(ui, Id::unique("rappel_settings_done"), "Done").clicked() {
                    events.push(SettingsEvent::Done);
                }
            });
        });
    });
    ui.advance_cursor_after_rect(rect);
}

// egui debug-asserts on `add_space` inside a grid, so bands reserve space directly.
fn spacer_row(ui: &mut egui::Ui, height: f32) {
    ui.allocate_space(Vec2::new(0.0, height));
    ui.end_row();
}

/// The form's content margin: the shared scrollbar band plus an 8 px inset on
/// every side, so no row runs flush against the edge it can be clipped at.
fn form_content_margin() -> egui::Margin {
    let inset = PANE_INSET as i8;
    let shared = scroll_content_margin();
    egui::Margin {
        left: shared.left + inset,
        right: shared.right + inset,
        top: shared.top + inset,
        bottom: shared.bottom + inset,
    }
}

/// Pads one header cell from above; the nested UI is what makes `add_space`
/// legal inside the grid.
fn header_cell(ui: &mut egui::Ui, add: impl FnOnce(&mut egui::Ui)) {
    ui.vertical(|ui| {
        ui.add_space(SECTION_HEADER_PAD);
        add(ui);
    });
}

/// A section header row: the title on the left and an optional control on the
/// right, both carrying the same top gap so they share one centre line.
fn section_header(ui: &mut egui::Ui, title: &str, control: impl FnOnce(&mut egui::Ui)) {
    header_cell(ui, |ui| {
        ui.allocate_ui_with_layout(
            Vec2::new(ui.available_width(), PILL_HEIGHT),
            egui::Layout::left_to_right(egui::Align::Center),
            |ui| ui.label(RichText::new(title).strong()),
        );
    });
    header_cell(ui, control);
    ui.end_row();
}

fn keybind_field(
    ui: &mut egui::Ui,
    keybind: &Keybind,
    registration: KeybindRegistration,
    capturing: bool,
    events: &mut Vec<SettingsEvent>,
) {
    let rect = egui::Rect::from_min_size(ui.cursor().min, Vec2::new(ui.available_width(), 28.0));
    let response = ui.interact(rect, Id::unique("rappel_settings_keybind"), Sense::click());
    ui.advance_cursor_after_rect(rect);
    let stroke = if capturing || response.has_focus() {
        Stroke::new(1.0, ACCENT)
    } else {
        ui.visuals().widgets.inactive.bg_stroke
    };
    ui.painter()
        .rect_filled(rect, 4.0, ui.visuals().widgets.inactive.weak_bg_fill);
    ui.painter()
        .rect_stroke(rect, 4.0, stroke, StrokeKind::Inside);

    let font = FontId::proportional(13.0);
    let failed = registration == KeybindRegistration::Failed;
    let text = if capturing || failed {
        CAPTURE_PLACEHOLDER.to_owned()
    } else {
        keybind.to_string()
    };
    let text_color = if capturing || failed {
        ui.visuals().weak_text_color()
    } else {
        ui.visuals().text_color()
    };
    let required = failed && !capturing;
    let left = rect.left_center() + Vec2::new(if required { 24.0 } else { 8.0 }, 0.0);
    ui.painter()
        .text(left, Align2::LEFT_CENTER, text, font.clone(), text_color);
    if required {
        ui.painter().text(
            rect.left_center() + Vec2::new(8.0, 0.0),
            Align2::LEFT_CENTER,
            "!",
            font.clone(),
            Color32::RED,
        );
        ui.painter().text(
            rect.right_center() - Vec2::new(8.0, 0.0),
            Align2::RIGHT_CENTER,
            "Required",
            font,
            Color32::RED,
        );
    }
    if response.clicked() {
        events.push(SettingsEvent::StartCapture);
    }
}

fn number(
    ui: &mut egui::Ui,
    form: &mut SettingsForm,
    field: NumberField,
    unit: &str,
    events: &mut Vec<SettingsEvent>,
) {
    ui.label(label_for(field));
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing.x = INLINE_GAP;
        let response = ui
            .scope(|ui| {
                let id = ui.next_auto_id();
                // A focused DragValue paints either a Button (active.bg_stroke) or a
                // TextEdit (selection.stroke); tint both so only one border shows.
                if ui.memory(|m| m.has_focus(id)) {
                    let width = ui.visuals().widgets.active.bg_stroke.width;
                    let accent = Stroke::new(width, ACCENT);
                    ui.visuals_mut().widgets.active.bg_stroke = accent;
                    ui.visuals_mut().selection.stroke = accent;
                }
                let input = match form.draft_mut(field) {
                    Some(draft) => {
                        capped(egui::DragValue::new(draft), SettingsForm::input_cap(field))
                    }
                    None => size_budget_input(form.size_budget_draft_mut()),
                };
                ui.add(
                    input
                        .speed(0.0)
                        .min_size(Vec2::new(NUMBER_FIELD_WIDTH, 0.0)),
                )
            })
            .inner;
        if response.changed() {
            events.push(SettingsEvent::Number(field));
        }
        if !unit.is_empty() {
            ui.label(unit);
        }
        if let Some(message) = form.validation_message(field) {
            ui.label(
                RichText::new(message)
                    .size(VALIDATION_FONT_SIZE)
                    .color(Color32::RED),
            );
        }
    });
}

/// Input above the cap is clamped to it rather than shown as out of range.
fn capped(input: egui::DragValue<'_>, cap: Option<i64>) -> egui::DragValue<'_> {
    match cap {
        Some(cap) => input.range(i64::MIN..=cap),
        None => input,
    }
}

/// Shows only the decimals a budget needs, so 10 MiB reads `10`, not `10.00`.
fn size_budget_input(draft: &mut f64) -> egui::DragValue<'_> {
    egui::DragValue::new(draft)
        .max_decimals(SIZE_BUDGET_DECIMALS)
        .custom_formatter(|value, _| {
            egui::emath::format_with_decimals_in_range(value, 0..=SIZE_BUDGET_DECIMALS)
        })
}

fn label_for(field: NumberField) -> &'static str {
    match field {
        NumberField::LeftPanePercent => "Left-Pane Width",
        NumberField::WindowWidth => "Window Width",
        NumberField::WindowHeight => "Window Height",
        NumberField::MaxEntries => "Maximum Entry Count",
        NumberField::SizeBudgetMib => "Total History Size Budget",
        NumberField::AgeWindowDays => "Age Window",
    }
}

/// One segment of a segmented selector: its label and whether the container
/// paints it lit.
struct Segment {
    label: &'static str,
    lit: bool,
}

/// The shared segmented painting: one rounded container holds the segments as
/// adjacent cells, with no gap between them, and reports the index of the
/// segment that was clicked. A lit segment is an accent chip inset inside its
/// segment; the others show accent text on the container's transparent fill.
/// Each segment is its own click widget, so Tab order and Space/Enter behave
/// as they do with the pills.
fn segmented_container(ui: &mut egui::Ui, id: Id, segments: &[Segment]) -> Option<usize> {
    // The container is allocated in one space, so it never wraps internally.
    let width: f32 = segments
        .iter()
        .map(|segment| pill_width(segment.label))
        .sum();
    let (_, container) = ui.allocate_space(Vec2::new(width, PILL_HEIGHT));
    let radius = PILL_HEIGHT / 2.0;
    ui.painter().rect_stroke(
        container,
        radius,
        Stroke::new(1.0, ACCENT),
        StrokeKind::Middle,
    );

    let mut picked = None;
    let mut left = container.left();
    for (index, segment) in segments.iter().enumerate() {
        let segment_width = pill_width(segment.label);
        let cell = Rect::from_min_size(
            egui::pos2(left, container.top()),
            Vec2::new(segment_width, PILL_HEIGHT),
        );
        let response = ui.interact(cell, id.with(segment.label), Sense::click());
        if segment.lit {
            // The chip sits inset inside its cell, clear of the container's outline.
            let chip = cell.shrink(SEGMENT_INSET);
            ui.painter()
                .rect_filled(chip, radius - SEGMENT_INSET, ACCENT);
        } else if response.hovered() {
            // The hovered segment's cell fills with the accent's translucent
            // hover fill — the same feedback the pills gave on hover.
            ui.painter().rect_filled(cell, radius, accent_fill());
        }
        if response.has_focus() {
            // The focused segment's outline thickens to 2 px on its cell
            // boundary; the container keeps its thin 1 px outline.
            ui.painter()
                .rect_stroke(cell, radius, Stroke::new(2.0, ACCENT), StrokeKind::Middle);
        }
        ui.painter().text(
            cell.center(),
            Align2::CENTER_CENTER,
            segment.label,
            FontId::proportional(11.0),
            if segment.lit { Color32::WHITE } else { ACCENT },
        );
        if response.clicked() {
            picked = Some(index);
        }
        left += segment_width;
    }
    picked
}

/// The unified segmented selector for one exclusive choice: exactly the
/// option equal to `selected` lights its segment, and a click on any segment
/// reports that option's value.
fn segmented_selector<T: Copy + Eq>(
    ui: &mut egui::Ui,
    id: Id,
    options: &[(T, &'static str)],
    selected: T,
) -> Option<T> {
    let segments: Vec<Segment> = options
        .iter()
        .map(|(value, label)| Segment {
            label,
            lit: *value == selected,
        })
        .collect();
    segmented_container(ui, id, &segments).map(|index| options[index].0)
}

// The row's segments in display order, each with the metadata a click picks;
// `None` and `All` sit at the ends of the row.
const LEFT_PANE_METADATA_SEGMENTS: [(LeftPaneMetadata, &str); 5] = [
    (LeftPaneMetadata::none(), "None"),
    (LeftPaneMetadata::age(), "Age"),
    (LeftPaneMetadata::char_count(), "Char Count"),
    (LeftPaneMetadata::line_count(), "Line Count"),
    (LeftPaneMetadata::all(), "All"),
];

fn left_pane_metadata_selector(
    ui: &mut egui::Ui,
    id: Id,
    selected: LeftPaneMetadata,
) -> Option<LeftPaneMetadata> {
    let segments: [Segment; 5] = LEFT_PANE_METADATA_SEGMENTS.map(|(value, label)| Segment {
        label,
        lit: metadata_segment_lit(selected, value),
    });
    let clicked = segmented_container(ui, id, &segments);
    clicked.map(|index| {
        let picked = LEFT_PANE_METADATA_SEGMENTS[index].0;
        pick_left_pane_metadata(selected, picked)
    })
}

/// Which of the row's segments light: `None` and `All` are exclusive against
/// the middle choices, and a middle choice stays unlit while `All` owns the
/// whole set.
fn metadata_segment_lit(selected: LeftPaneMetadata, value: LeftPaneMetadata) -> bool {
    if value == LeftPaneMetadata::none() {
        selected == LeftPaneMetadata::none()
    } else if value == LeftPaneMetadata::all() {
        selected == LeftPaneMetadata::all()
    } else {
        // All owns the whole set, so the middle choices stay unlit until a
        // choice is picked; only one end of the row can be selected at once.
        selected != LeftPaneMetadata::all() && selected.contains(value)
    }
}

/// `picked` is `none()`, `all()` or one of the three flags.
fn pick_left_pane_metadata(
    current: LeftPaneMetadata,
    picked: LeftPaneMetadata,
) -> LeftPaneMetadata {
    if picked == LeftPaneMetadata::none() {
        return LeftPaneMetadata::none();
    }
    if picked == LeftPaneMetadata::all() {
        return LeftPaneMetadata::all();
    }
    // All is exclusive: a middle pick starts a fresh combination instead of
    // switching one flag off inside the full set.
    if current == LeftPaneMetadata::all() {
        return picked;
    }
    if current.contains(picked) {
        current.without(picked)
    } else {
        current.union(picked)
    }
}

fn button_width(label: &str) -> f32 {
    label.chars().count() as f32 * BUTTON_CHAR_WIDTH + BUTTON_PADDING
}

/// Filled means primary action; outlined means secondary action.
#[derive(Clone, Copy)]
enum ButtonTreatment {
    Primary,
    Secondary,
}

fn outlined_button(ui: &mut egui::Ui, id: Id, label: &str) -> egui::Response {
    button(ui, id, label, ButtonTreatment::Secondary)
}

fn primary_button(ui: &mut egui::Ui, id: Id, label: &str) -> egui::Response {
    button(ui, id, label, ButtonTreatment::Primary)
}

fn button(ui: &mut egui::Ui, id: Id, label: &str, treatment: ButtonTreatment) -> egui::Response {
    // Allocate through the layout so a wrapping row can move the button to the
    // next line; a hand-placed rect bypasses wrapping entirely.
    let (_, rect) = ui.allocate_space(Vec2::new(button_width(label), BUTTON_HEIGHT));
    let response = ui.interact(rect, id, Sense::click());
    let (fill, stroke, text_color) = match treatment {
        ButtonTreatment::Primary => (ACCENT, None, Color32::WHITE),
        ButtonTreatment::Secondary => (
            if response.hovered() {
                accent_fill()
            } else {
                Color32::TRANSPARENT
            },
            Some(Stroke::new(BUTTON_OUTLINE_WIDTH, ACCENT)),
            ACCENT,
        ),
    };
    ui.painter().rect_filled(rect, BUTTON_CORNER_RADIUS, fill);
    if let Some(stroke) = stroke {
        ui.painter()
            .rect_stroke(rect, BUTTON_CORNER_RADIUS, stroke, StrokeKind::Middle);
    }
    if response.has_focus() {
        ui.painter().rect_stroke(
            rect.expand(BUTTON_FOCUS_MARGIN),
            BUTTON_CORNER_RADIUS,
            Stroke::new(BUTTON_FOCUS_WIDTH, ACCENT),
            StrokeKind::Middle,
        );
    }
    ui.painter().text(
        rect.center(),
        Align2::CENTER_CENTER,
        label,
        FontId::proportional(BUTTON_FONT_SIZE),
        text_color,
    );
    response
}

#[cfg(test)]
mod tests {
    use rappel_core::LeftPaneMetadata;

    use super::pick_left_pane_metadata;

    #[test]
    fn left_pane_none_and_all_pills_clear_or_fill_every_flag() {
        let combined = LeftPaneMetadata::age().union(LeftPaneMetadata::line_count());
        assert_eq!(
            pick_left_pane_metadata(combined, LeftPaneMetadata::none()),
            LeftPaneMetadata::none()
        );
        assert_eq!(
            pick_left_pane_metadata(combined, LeftPaneMetadata::all()),
            LeftPaneMetadata::all()
        );
        assert_eq!(
            pick_left_pane_metadata(LeftPaneMetadata::none(), LeftPaneMetadata::all()),
            LeftPaneMetadata::all()
        );
    }

    #[test]
    fn left_pane_middle_pills_toggle_and_combine() {
        let age = LeftPaneMetadata::age();
        let char_count = LeftPaneMetadata::char_count();
        assert_eq!(pick_left_pane_metadata(LeftPaneMetadata::none(), age), age);
        assert_eq!(
            pick_left_pane_metadata(age, char_count),
            age.union(char_count)
        );
        assert_eq!(
            pick_left_pane_metadata(age.union(char_count), age),
            char_count
        );
        assert_eq!(
            pick_left_pane_metadata(char_count, char_count),
            LeftPaneMetadata::none()
        );
    }

    #[test]
    fn left_pane_middle_pill_while_all_is_selected_leaves_only_that_pill() {
        assert_eq!(
            pick_left_pane_metadata(LeftPaneMetadata::all(), LeftPaneMetadata::line_count()),
            LeftPaneMetadata::line_count()
        );
    }
}
