//! Rendering of the full-window settings view. Widgets only report intents;
//! core values, validation and persistence belong to the shell.

use eframe::egui::{
    self, Align2, Color32, Event, FontFamily, FontId, Id, InputState, Key as EguiKey,
    Modifiers as EguiModifiers, Rect, RichText, Sense, Stroke, StrokeKind, Vec2,
};
use rappel_core::{
    ClearFilterField, FilterMode, Keybind, KeybindKey, KeybindModifiers, KeybindRegistration,
    LeftPaneMetadata, Settings, WhiteSpaceHints,
};

use crate::settings_form::{NumberField, SIZE_BUDGET_DECIMALS, SettingsForm};
use crate::view::{PANE_INSET, accent_fill, pill_widget};
use crate::{ACCENT, BOLD_FONT_NAME, FILTER_ROW_HEIGHT, scroll_content_margin};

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
// Must stay the Filter row's height: both screens share one panel margin and
// draw their top band first, so the Done button centers on the gear only while
// the two bands are equal tall.
const HEADER_HEIGHT: f32 = FILTER_ROW_HEIGHT;
const HEADER_FONT_SIZE: f32 = 20.0;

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
    let mut events = Vec::new();
    header(ui, &mut events);
    // The top inset the panes keep below the filter row, so both screens start
    // their content the same distance from their band.
    ui.add_space(PANE_INSET);
    egui::ScrollArea::vertical()
        .id_salt("rappel_settings_form")
        .auto_shrink([false, false])
        .content_margin(scroll_content_margin())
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

                    spaced_section_title(ui, "Layout & Window");
                    ui.end_row();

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
                    if let Some(visible) = pill_selector(
                        ui,
                        Id::unique("rappel_settings_right_pane"),
                        &[(true, "Visible"), (false, "Hidden")],
                        view.right_visible,
                    ) {
                        events.push(SettingsEvent::RightPane(visible));
                    }
                    ui.end_row();

                    ui.label("Right-Pane Line Numbers");
                    if let Some(visible) = pill_selector(
                        ui,
                        Id::unique("rappel_settings_right_pane_line_numbers"),
                        &[(true, "Visible"), (false, "Hidden")],
                        view.settings.right_pane_line_numbers,
                    ) {
                        events.push(SettingsEvent::RightPaneLineNumbers(visible));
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

                    ui.label("Clear Filter Field");
                    if let Some(choice) = pill_selector(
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

fn spaced_section_title(ui: &mut egui::Ui, title: &str) {
    spacer_row(ui, 10.0);
    ui.label(RichText::new(title).strong());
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
const LEFT_PANE_METADATA_FLAGS: [(&str, LeftPaneMetadata); 3] = [
    ("Age", LeftPaneMetadata::age()),
    ("Char Count", LeftPaneMetadata::char_count()),
    ("Line Count", LeftPaneMetadata::line_count()),
];

fn left_pane_metadata_selector(
    ui: &mut egui::Ui,
    id: Id,
    selected: LeftPaneMetadata,
) -> Option<LeftPaneMetadata> {
    let mut picked = None;
    ui.horizontal_wrapped(|ui| {
        if choice_pill(
            ui,
            id.with("None"),
            "None",
            selected == LeftPaneMetadata::none(),
        )
        .clicked()
        {
            picked = Some(pick_left_pane_metadata(selected, LeftPaneMetadata::none()));
        }
        for (label, flag) in LEFT_PANE_METADATA_FLAGS {
            // All owns the whole set, so the middle pills stay unlit until a
            // flag is picked; only one end of the row can be selected at once.
            let lit = selected != LeftPaneMetadata::all() && selected.contains(flag);
            if choice_pill(ui, id.with(label), label, lit).clicked() {
                picked = Some(pick_left_pane_metadata(selected, flag));
            }
        }
        if choice_pill(
            ui,
            id.with("All"),
            "All",
            selected == LeftPaneMetadata::all(),
        )
        .clicked()
        {
            picked = Some(pick_left_pane_metadata(selected, LeftPaneMetadata::all()));
        }
    });
    picked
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

/// A key press while capturing, reduced to the combo or a cancellation.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum CaptureOutcome {
    None,
    Cancelled,
    Captured(Keybind),
}

pub(crate) fn take_capture_key(input: &mut InputState) -> CaptureOutcome {
    // Read before the retain: the closure must not borrow `input` twice.
    let win = input.key_down(EguiKey::SuperLeft) || input.key_down(EguiKey::SuperRight);
    let mut outcome = CaptureOutcome::None;
    input.events.retain(|event| match event {
        Event::Key {
            key,
            physical_key,
            pressed: true,
            modifiers,
            ..
        } => {
            let keybind =
                (*physical_key).and_then(|physical| keybind_from(physical, *modifiers, win));
            if *key == EguiKey::Escape {
                outcome = CaptureOutcome::Cancelled;
            } else if let Some(keybind) = keybind {
                outcome = CaptureOutcome::Captured(keybind);
            }
            false
        }
        Event::Text(_) => false,
        _ => true,
    });
    outcome
}

/// The keybind for a physical key press, or `None` for a key that cannot be
/// bound; the event stays consumed either way.
fn keybind_from(physical: EguiKey, modifiers: EguiModifiers, win: bool) -> Option<Keybind> {
    let key = match physical {
        EguiKey::ArrowUp => KeybindKey::ArrowUp,
        EguiKey::ArrowDown => KeybindKey::ArrowDown,
        EguiKey::ArrowLeft => KeybindKey::ArrowLeft,
        EguiKey::ArrowRight => KeybindKey::ArrowRight,
        EguiKey::Tab => KeybindKey::Tab,
        EguiKey::Backspace => KeybindKey::Backspace,
        EguiKey::Enter => KeybindKey::Enter,
        EguiKey::Space => KeybindKey::Space,
        EguiKey::Insert => KeybindKey::Insert,
        EguiKey::Delete => KeybindKey::Delete,
        EguiKey::Home => KeybindKey::Home,
        EguiKey::End => KeybindKey::End,
        EguiKey::PageUp => KeybindKey::PageUp,
        EguiKey::PageDown => KeybindKey::PageDown,
        EguiKey::Comma => KeybindKey::Comma,
        EguiKey::Backslash => KeybindKey::Backslash,
        EguiKey::Slash => KeybindKey::Slash,
        EguiKey::OpenBracket => KeybindKey::BracketLeft,
        EguiKey::CloseBracket => KeybindKey::BracketRight,
        EguiKey::Backtick => KeybindKey::Backquote,
        EguiKey::Minus => KeybindKey::Minus,
        EguiKey::Period => KeybindKey::Period,
        EguiKey::Plus => KeybindKey::NumpadAdd,
        EguiKey::Equals => KeybindKey::Equal,
        EguiKey::Semicolon => KeybindKey::Semicolon,
        EguiKey::Quote => KeybindKey::Quote,
        EguiKey::Num0 => KeybindKey::Digit0,
        EguiKey::Num1 => KeybindKey::Digit1,
        EguiKey::Num2 => KeybindKey::Digit2,
        EguiKey::Num3 => KeybindKey::Digit3,
        EguiKey::Num4 => KeybindKey::Digit4,
        EguiKey::Num5 => KeybindKey::Digit5,
        EguiKey::Num6 => KeybindKey::Digit6,
        EguiKey::Num7 => KeybindKey::Digit7,
        EguiKey::Num8 => KeybindKey::Digit8,
        EguiKey::Num9 => KeybindKey::Digit9,
        EguiKey::A => KeybindKey::KeyA,
        EguiKey::B => KeybindKey::KeyB,
        EguiKey::C => KeybindKey::KeyC,
        EguiKey::D => KeybindKey::KeyD,
        EguiKey::E => KeybindKey::KeyE,
        EguiKey::F => KeybindKey::KeyF,
        EguiKey::G => KeybindKey::KeyG,
        EguiKey::H => KeybindKey::KeyH,
        EguiKey::I => KeybindKey::KeyI,
        EguiKey::J => KeybindKey::KeyJ,
        EguiKey::K => KeybindKey::KeyK,
        EguiKey::L => KeybindKey::KeyL,
        EguiKey::M => KeybindKey::KeyM,
        EguiKey::N => KeybindKey::KeyN,
        EguiKey::O => KeybindKey::KeyO,
        EguiKey::P => KeybindKey::KeyP,
        EguiKey::Q => KeybindKey::KeyQ,
        EguiKey::R => KeybindKey::KeyR,
        EguiKey::S => KeybindKey::KeyS,
        EguiKey::T => KeybindKey::KeyT,
        EguiKey::U => KeybindKey::KeyU,
        EguiKey::V => KeybindKey::KeyV,
        EguiKey::W => KeybindKey::KeyW,
        EguiKey::X => KeybindKey::KeyX,
        EguiKey::Y => KeybindKey::KeyY,
        EguiKey::Z => KeybindKey::KeyZ,
        EguiKey::F1 => KeybindKey::F1,
        EguiKey::F2 => KeybindKey::F2,
        EguiKey::F3 => KeybindKey::F3,
        EguiKey::F4 => KeybindKey::F4,
        EguiKey::F5 => KeybindKey::F5,
        EguiKey::F6 => KeybindKey::F6,
        EguiKey::F7 => KeybindKey::F7,
        EguiKey::F8 => KeybindKey::F8,
        EguiKey::F9 => KeybindKey::F9,
        EguiKey::F10 => KeybindKey::F10,
        EguiKey::F11 => KeybindKey::F11,
        EguiKey::F12 => KeybindKey::F12,
        EguiKey::F13 => KeybindKey::F13,
        EguiKey::F14 => KeybindKey::F14,
        EguiKey::F15 => KeybindKey::F15,
        EguiKey::F16 => KeybindKey::F16,
        EguiKey::F17 => KeybindKey::F17,
        EguiKey::F18 => KeybindKey::F18,
        EguiKey::F19 => KeybindKey::F19,
        EguiKey::F20 => KeybindKey::F20,
        EguiKey::F21 => KeybindKey::F21,
        EguiKey::F22 => KeybindKey::F22,
        EguiKey::F23 => KeybindKey::F23,
        EguiKey::F24 => KeybindKey::F24,
        EguiKey::BrowserBack => KeybindKey::BrowserBack,
        EguiKey::BrowserForward => KeybindKey::BrowserForward,
        EguiKey::BrowserRefresh => KeybindKey::BrowserRefresh,
        EguiKey::BrowserSearch => KeybindKey::BrowserSearch,
        EguiKey::BrowserHome => KeybindKey::BrowserHome,
        EguiKey::BrowserFavorites => KeybindKey::BrowserFavorites,
        EguiKey::BrowserStop => KeybindKey::BrowserStop,
        EguiKey::MediaPlayPause => KeybindKey::MediaPlayPause,
        EguiKey::MediaTrackNext => KeybindKey::MediaTrackNext,
        EguiKey::MediaTrackPrevious => KeybindKey::MediaTrackPrevious,
        EguiKey::MediaStop => KeybindKey::MediaStop,
        EguiKey::AudioVolumeMute => KeybindKey::AudioVolumeMute,
        EguiKey::AudioVolumeDown => KeybindKey::AudioVolumeDown,
        EguiKey::AudioVolumeUp => KeybindKey::AudioVolumeUp,
        EguiKey::LaunchMail => KeybindKey::LaunchMail,
        EguiKey::LaunchApp1 => KeybindKey::LaunchApp1,
        EguiKey::LaunchApp2 => KeybindKey::LaunchApp2,
        EguiKey::IntlBackslash => KeybindKey::IntlBackslash,
        EguiKey::CapsLock => KeybindKey::CapsLock,
        EguiKey::NumLock => KeybindKey::NumLock,
        EguiKey::ScrollLock => KeybindKey::ScrollLock,
        EguiKey::PrintScreen => KeybindKey::PrintScreen,
        EguiKey::Pause => KeybindKey::Pause,
        EguiKey::Menu => KeybindKey::ContextMenu,
        EguiKey::Help => KeybindKey::Help,
        EguiKey::Sleep => KeybindKey::Sleep,
        EguiKey::Escape
        | EguiKey::Copy
        | EguiKey::Cut
        | EguiKey::Paste
        | EguiKey::Colon
        | EguiKey::Pipe
        | EguiKey::Questionmark
        | EguiKey::Exclamationmark
        | EguiKey::OpenCurlyBracket
        | EguiKey::CloseCurlyBracket
        | EguiKey::F25
        | EguiKey::F26
        | EguiKey::F27
        | EguiKey::F28
        | EguiKey::F29
        | EguiKey::F30
        | EguiKey::F31
        | EguiKey::F32
        | EguiKey::F33
        | EguiKey::F34
        | EguiKey::F35
        | EguiKey::Fn
        | EguiKey::Eject
        | EguiKey::Power
        | EguiKey::Clear
        | EguiKey::ShiftLeft
        | EguiKey::ShiftRight
        | EguiKey::ControlLeft
        | EguiKey::ControlRight
        | EguiKey::AltLeft
        | EguiKey::AltRight
        | EguiKey::SuperLeft
        | EguiKey::SuperRight => return None,
    };
    Some(Keybind::new(
        KeybindModifiers {
            ctrl: modifiers.ctrl,
            alt: modifiers.alt,
            shift: modifiers.shift,
            win,
        },
        key,
    ))
}

#[cfg(test)]
mod tests {
    use eframe::egui::{Event, InputState, Key, Modifiers, pos2};
    use rappel_core::{Keybind, KeybindKey, KeybindModifiers, LeftPaneMetadata, WhiteSpaceHints};

    use super::{
        CaptureOutcome, keybind_from, pick_left_pane_metadata, pick_white_space_hints,
        take_capture_key,
    };

    fn key_event(key: Key, modifiers: Modifiers) -> Event {
        Event::Key {
            key,
            physical_key: Some(key),
            pressed: true,
            repeat: false,
            modifiers,
        }
    }

    fn ctrl_k() -> Keybind {
        Keybind::new(
            KeybindModifiers {
                ctrl: true,
                ..KeybindModifiers::default()
            },
            KeybindKey::KeyK,
        )
    }

    #[test]
    fn a_backtick_with_alt_becomes_the_shipped_keybind_text() {
        let modifiers = Modifiers {
            alt: true,
            ..Modifiers::NONE
        };
        let keybind = keybind_from(Key::Backtick, modifiers, false).expect("alt+backtick");
        assert_eq!(keybind.to_string(), "alt+backquote");
    }

    #[test]
    fn a_letter_keeps_its_modifiers_in_a_stable_order() {
        let modifiers = Modifiers {
            ctrl: true,
            shift: true,
            ..Modifiers::NONE
        };
        assert_eq!(
            keybind_from(Key::K, modifiers, false),
            Some(Keybind::new(
                KeybindModifiers {
                    ctrl: true,
                    shift: true,
                    ..KeybindModifiers::default()
                },
                KeybindKey::KeyK
            ))
        );
    }

    #[test]
    fn modifier_keys_alone_do_not_finish_capture() {
        assert_eq!(keybind_from(Key::AltLeft, Modifiers::NONE, false), None);
        assert_eq!(keybind_from(Key::ShiftRight, Modifiers::NONE, false), None);
        assert_eq!(keybind_from(Key::SuperLeft, Modifiers::NONE, false), None);
        assert_eq!(keybind_from(Key::Escape, Modifiers::NONE, false), None);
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
            CaptureOutcome::Captured(ctrl_k())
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
    fn capture_uses_the_physical_key() {
        let shift = Modifiers {
            shift: true,
            ..Modifiers::NONE
        };
        let mut input = InputState::default();
        input.events.push(Event::Key {
            key: Key::OpenCurlyBracket,
            physical_key: Some(Key::OpenBracket),
            pressed: true,
            repeat: false,
            modifiers: shift,
        });
        assert_eq!(
            take_capture_key(&mut input),
            CaptureOutcome::Captured(Keybind::new(
                KeybindModifiers {
                    shift: true,
                    ..KeybindModifiers::default()
                },
                KeybindKey::BracketLeft
            ))
        );

        let mut input = InputState::default();
        input.events.push(Event::Key {
            key: Key::Exclamationmark,
            physical_key: Some(Key::Num1),
            pressed: true,
            repeat: false,
            modifiers: shift,
        });
        assert_eq!(
            take_capture_key(&mut input),
            CaptureOutcome::Captured(Keybind::new(
                KeybindModifiers {
                    shift: true,
                    ..KeybindModifiers::default()
                },
                KeybindKey::Digit1
            ))
        );
    }

    #[test]
    fn a_press_outside_the_keybind_set_keeps_listening() {
        for key in [Key::F25, Key::Fn, Key::Power, Key::Copy] {
            let mut input = InputState::default();
            input.events.push(key_event(key, Modifiers::NONE));
            assert_eq!(
                take_capture_key(&mut input),
                CaptureOutcome::None,
                "{key:?} was captured"
            );
            assert!(input.events.is_empty(), "{key:?} was not consumed");
        }

        let mut input = InputState::default();
        input.events.push(Event::Key {
            key: Key::A,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Modifiers::NONE,
        });
        assert_eq!(take_capture_key(&mut input), CaptureOutcome::None);
        assert!(
            input.events.is_empty(),
            "a press without a physical key was not consumed"
        );
    }

    #[test]
    fn a_held_win_key_is_recorded() {
        let mut input = InputState::default();
        input.keys_down.insert(Key::SuperLeft);
        input.events.push(key_event(Key::K, Modifiers::NONE));
        assert_eq!(
            take_capture_key(&mut input),
            CaptureOutcome::Captured(Keybind::new(
                KeybindModifiers {
                    win: true,
                    ..KeybindModifiers::default()
                },
                KeybindKey::KeyK
            ))
        );
    }

    #[test]
    fn every_keybind_key_is_capturable() {
        for expected in KeybindKey::ALL {
            let found = Key::ALL.iter().find(|&physical| {
                keybind_from(*physical, Modifiers::NONE, false)
                    == Some(Keybind::new(KeybindModifiers::default(), expected))
            });
            assert!(found.is_some(), "no egui key captures {expected:?}");
        }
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
