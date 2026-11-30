//! Rendering of the full-window settings view. Widgets only report intents;
//! core values, validation and persistence belong to the shell.

use eframe::egui::{
    self, Align2, Color32, Event, FontId, Id, InputState, Key as EguiKey,
    Modifiers as EguiModifiers, RichText, Sense, Stroke, StrokeKind, Vec2,
};
use rappel_core::{FilterMode, KeybindField, LeftPaneMetadata, Settings, WhiteSpaceHints};

use crate::ACCENT;
use crate::settings_form::{NumberField, SIZE_BUDGET_DECIMALS, SettingsForm};
use crate::view::{accent_fill, metadata_label, pill_widget};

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

/// An intent reported by a settings widget; never a state change itself.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum SettingsEvent {
    Done,
    RestoreDefaults,
    Number(NumberField),
    Metadata(LeftPaneMetadata),
    RightPane(bool),
    FilterMode(FilterMode),
    WhiteSpaceHints(WhiteSpaceHints),
    StartCapture,
}

/// Everything the view needs for one frame, grouped to keep render calls short.
pub(crate) struct SettingsView<'a> {
    pub form: &'a mut SettingsForm,
    pub settings: &'a Settings,
    pub keybind_field: &'a KeybindField,
    pub capturing: bool,
    pub right_visible: bool,
}

pub(crate) fn show(ui: &mut egui::Ui, view: SettingsView<'_>) -> Vec<SettingsEvent> {
    let mut events = Vec::new();
    egui::ScrollArea::vertical()
        .id_salt("rappel_settings_form")
        .auto_shrink([false, false])
        .show(ui, |ui| {
            egui::Grid::new("rappel_settings_grid")
                .num_columns(2)
                .striped(false)
                .spacing(Vec2::new(8.0, 8.0))
                .show(ui, |ui| {
                    ui.label(RichText::new("Global Keybind").strong());
                    keybind_field(ui, view.keybind_field, view.capturing, &mut events);
                    ui.end_row();

                    spaced_section_title(ui, "Layout & Window");
                    ui.end_row();

                    ui.label("Left-Pane Metadata");
                    if let Some(metadata) = pill_selector(
                        ui,
                        Id::unique("rappel_settings_metadata"),
                        &[
                            (
                                LeftPaneMetadata::None,
                                metadata_label(LeftPaneMetadata::None),
                            ),
                            (LeftPaneMetadata::Age, metadata_label(LeftPaneMetadata::Age)),
                            (
                                LeftPaneMetadata::CharCount,
                                metadata_label(LeftPaneMetadata::CharCount),
                            ),
                            (
                                LeftPaneMetadata::Both,
                                metadata_label(LeftPaneMetadata::Both),
                            ),
                        ],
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
                    if let Some(visible) = pill_selector(
                        ui,
                        Id::unique("rappel_settings_right_pane"),
                        &[(true, "Visible"), (false, "Hidden")],
                        view.right_visible,
                    ) {
                        events.push(SettingsEvent::RightPane(visible));
                    }
                    ui.end_row();

                    number(ui, view.form, NumberField::WindowWidth, "px", &mut events);
                    ui.end_row();
                    number(ui, view.form, NumberField::WindowHeight, "px", &mut events);
                    ui.end_row();

                    spaced_section_title(ui, "History Limits");
                    ui.end_row();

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

                    spaced_section_title(ui, "Filtering");
                    if let Some(mode) = pill_selector(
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
                    ui.end_row();

                    ui.label("White Space Hints");
                    if let Some(hints) = white_space_hints_selector(
                        ui,
                        Id::unique("rappel_settings_white_space_hints"),
                        view.settings.white_space_hints,
                    ) {
                        events.push(SettingsEvent::WhiteSpaceHints(hints));
                    }
                    ui.end_row();

                    spacer_row(ui, 10.0);
                    right_column_row(ui, |ui| {
                        let restore_label = "Restore defaults";
                        let done_label = "Done";
                        let buttons_fit = ui.available_width()
                            >= button_width(restore_label)
                                + ui.spacing().item_spacing.x
                                + button_width(done_label);
                        ui.horizontal_wrapped(|ui| {
                            if outlined_button(
                                ui,
                                Id::unique("rappel_settings_defaults"),
                                restore_label,
                            )
                            .clicked()
                            {
                                events.push(SettingsEvent::RestoreDefaults);
                            }
                            if buttons_fit {
                                // A wrapping layout's `available_width` is the whole cell;
                                // the pre-wrap rect is what shrinks along the current line.
                                let gap = (ui.available_rect_before_wrap().width()
                                    - button_width(done_label))
                                .max(0.0);
                                ui.add_space(gap);
                            }
                            if primary_button(ui, Id::unique("rappel_settings_done"), done_label)
                                .clicked()
                            {
                                events.push(SettingsEvent::Done);
                            }
                        });
                    });
                });
        });
    events
}

// egui debug-asserts on `add_space` inside a grid, so bands reserve space directly.
fn spacer_row(ui: &mut egui::Ui, height: f32) {
    ui.allocate_space(Vec2::new(0.0, height));
    ui.end_row();
}

fn spaced_section_title(ui: &mut egui::Ui, title: &str) {
    spacer_row(ui, 10.0);
    ui.label(RichText::new(title).strong());
}

fn right_column_row(ui: &mut egui::Ui, control: impl FnOnce(&mut egui::Ui)) {
    ui.allocate_space(Vec2::ZERO);
    control(ui);
    ui.end_row();
}

fn keybind_field(
    ui: &mut egui::Ui,
    field: &KeybindField,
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
    let saved = field.displayed();
    let text = if capturing || saved.is_empty() {
        CAPTURE_PLACEHOLDER
    } else {
        saved
    };
    let text_color = if capturing || saved.is_empty() {
        ui.visuals().weak_text_color()
    } else {
        ui.visuals().text_color()
    };
    let required = field.is_required() && !capturing;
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

fn pill_selector<T: Copy + Eq>(
    ui: &mut egui::Ui,
    id: Id,
    options: &[(T, &'static str)],
    selected: T,
) -> Option<T> {
    let mut picked = None;
    ui.horizontal_wrapped(|ui| {
        for (value, label) in options {
            let response = choice_pill(ui, id.with(label), label, *value == selected);
            if response.clicked() {
                picked = Some(*value);
            }
        }
    });
    picked
}

// Flags are listed in pill order; `None` and `All` sit at the ends of the row.
const WHITE_SPACE_HINT_FLAGS: [(&str, WhiteSpaceHints); 4] = [
    ("White Space Only", WhiteSpaceHints::white_space_only()),
    (
        "Leading White Space",
        WhiteSpaceHints::leading_white_space(),
    ),
    (
        "Trailing White Space",
        WhiteSpaceHints::trailing_white_space(),
    ),
    (
        "Consecutive White Space",
        WhiteSpaceHints::consecutive_white_space(),
    ),
];

fn white_space_hints_selector(
    ui: &mut egui::Ui,
    id: Id,
    selected: WhiteSpaceHints,
) -> Option<WhiteSpaceHints> {
    let mut picked = None;
    ui.horizontal_wrapped(|ui| {
        if choice_pill(
            ui,
            id.with("None"),
            "None",
            selected == WhiteSpaceHints::none(),
        )
        .clicked()
        {
            picked = Some(pick_white_space_hints(selected, WhiteSpaceHints::none()));
        }
        for (label, flag) in WHITE_SPACE_HINT_FLAGS {
            // All owns the whole set, so the middle pills stay unlit until a
            // flag is picked; only one end of the row can be selected at once.
            let lit = selected != WhiteSpaceHints::all() && selected.contains(flag);
            if choice_pill(ui, id.with(label), label, lit).clicked() {
                picked = Some(pick_white_space_hints(selected, flag));
            }
        }
        if choice_pill(
            ui,
            id.with("All"),
            "All",
            selected == WhiteSpaceHints::all(),
        )
        .clicked()
        {
            picked = Some(pick_white_space_hints(selected, WhiteSpaceHints::all()));
        }
    });
    picked
}

/// `picked` is `none()`, `all()` or one of the four flags.
fn pick_white_space_hints(current: WhiteSpaceHints, picked: WhiteSpaceHints) -> WhiteSpaceHints {
    if picked == WhiteSpaceHints::none() {
        return WhiteSpaceHints::none();
    }
    if picked == WhiteSpaceHints::all() {
        return WhiteSpaceHints::all();
    }
    // All is exclusive: a middle pick starts a fresh combination instead of
    // switching one flag off inside the full set.
    if current == WhiteSpaceHints::all() {
        return picked;
    }
    if current.contains(picked) {
        current.without(picked)
    } else {
        current.union(picked)
    }
}

fn choice_pill(ui: &mut egui::Ui, id: Id, label: &str, selected: bool) -> egui::Response {
    pill_widget(ui, id, label, 20.0, selected)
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

/// A key press while capturing, reduced to the combo text or a cancellation.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) enum CaptureOutcome {
    None,
    Cancelled,
    Captured(String),
}

pub(crate) fn take_capture_key(input: &mut InputState) -> CaptureOutcome {
    let mut outcome = CaptureOutcome::None;
    input.events.retain(|event| match event {
        Event::Key {
            key,
            pressed: true,
            modifiers,
            ..
        } => {
            if *key == EguiKey::Escape {
                outcome = CaptureOutcome::Cancelled;
            } else if let Some(combo) = keybind_combo(*key, *modifiers) {
                outcome = CaptureOutcome::Captured(combo);
            }
            false
        }
        Event::Text(_) => false,
        _ => true,
    });
    outcome
}

fn keybind_combo(key: EguiKey, modifiers: EguiModifiers) -> Option<String> {
    if matches!(
        key,
        EguiKey::ShiftLeft
            | EguiKey::ShiftRight
            | EguiKey::ControlLeft
            | EguiKey::ControlRight
            | EguiKey::AltLeft
            | EguiKey::AltRight
            | EguiKey::SuperLeft
            | EguiKey::SuperRight
            | EguiKey::Escape
    ) {
        return None;
    }
    let base = match key {
        EguiKey::Backtick => "backquote".to_owned(),
        _ => key.name().to_ascii_lowercase(),
    };
    let mut parts = Vec::new();
    if modifiers.ctrl {
        parts.push("ctrl".to_owned());
    }
    if modifiers.alt {
        parts.push("alt".to_owned());
    }
    if modifiers.shift {
        parts.push("shift".to_owned());
    }
    parts.push(base);
    Some(parts.join("+"))
}

#[cfg(test)]
mod tests {
    use eframe::egui::{Event, InputState, Key, Modifiers, pos2};
    use rappel_core::WhiteSpaceHints;

    use super::{CaptureOutcome, keybind_combo, pick_white_space_hints, take_capture_key};

    fn key_event(key: Key, modifiers: Modifiers) -> Event {
        Event::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers,
        }
    }

    #[test]
    fn a_backtick_with_alt_becomes_the_shipped_keybind_text() {
        let modifiers = Modifiers {
            alt: true,
            ..Modifiers::NONE
        };
        assert_eq!(
            keybind_combo(Key::Backtick, modifiers),
            Some("alt+backquote".to_owned())
        );
    }

    #[test]
    fn a_letter_keeps_its_modifiers_in_a_stable_order() {
        let modifiers = Modifiers {
            ctrl: true,
            shift: true,
            ..Modifiers::NONE
        };
        assert_eq!(
            keybind_combo(Key::K, modifiers),
            Some("ctrl+shift+k".to_owned())
        );
    }

    #[test]
    fn modifier_keys_alone_do_not_finish_capture() {
        assert_eq!(keybind_combo(Key::AltLeft, Modifiers::NONE), None);
        assert_eq!(keybind_combo(Key::ShiftRight, Modifiers::NONE), None);
        assert_eq!(keybind_combo(Key::Escape, Modifiers::NONE), None);
    }

    #[test]
    fn a_captured_key_drops_its_companion_text_but_not_pointer_events() {
        let mut input = InputState::default();
        input.events.push(Event::Text("k".to_owned()));
        input.events.push(Event::PointerMoved(pos2(1.0, 2.0)));
        input.events.push(key_event(
            Key::K,
            Modifiers {
                ctrl: true,
                ..Modifiers::NONE
            },
        ));
        assert_eq!(
            take_capture_key(&mut input),
            CaptureOutcome::Captured("ctrl+k".to_owned())
        );
        assert_eq!(input.events, vec![Event::PointerMoved(pos2(1.0, 2.0))]);
    }

    #[test]
    fn escape_cancels_capture() {
        let mut input = InputState::default();
        input.events.push(key_event(Key::Escape, Modifiers::NONE));
        assert_eq!(take_capture_key(&mut input), CaptureOutcome::Cancelled);
        assert!(input.events.is_empty());
    }

    #[test]
    fn none_and_all_pills_clear_every_other_hint() {
        let combined =
            WhiteSpaceHints::leading_white_space().union(WhiteSpaceHints::trailing_white_space());
        assert_eq!(
            pick_white_space_hints(combined, WhiteSpaceHints::none()),
            WhiteSpaceHints::none()
        );
        assert_eq!(
            pick_white_space_hints(combined, WhiteSpaceHints::all()),
            WhiteSpaceHints::all()
        );
        assert_eq!(
            pick_white_space_hints(WhiteSpaceHints::none(), WhiteSpaceHints::all()),
            WhiteSpaceHints::all()
        );
    }

    #[test]
    fn middle_pills_toggle_and_combine() {
        let leading = WhiteSpaceHints::leading_white_space();
        let trailing = WhiteSpaceHints::trailing_white_space();
        assert_eq!(
            pick_white_space_hints(WhiteSpaceHints::none(), leading),
            leading
        );
        assert_eq!(
            pick_white_space_hints(leading, trailing),
            leading.union(trailing)
        );
        assert_eq!(
            pick_white_space_hints(leading.union(trailing), leading),
            trailing
        );
        assert_eq!(
            pick_white_space_hints(trailing, trailing),
            WhiteSpaceHints::none()
        );
    }

    #[test]
    fn picking_a_middle_flag_clears_all() {
        assert_eq!(
            pick_white_space_hints(
                WhiteSpaceHints::all(),
                WhiteSpaceHints::leading_white_space()
            ),
            WhiteSpaceHints::leading_white_space()
        );
    }
}
