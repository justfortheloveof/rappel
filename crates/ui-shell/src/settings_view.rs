//! Rendering of the full-window settings view. Widgets only report intents;
//! core values, validation and persistence belong to the shell.

use eframe::egui::{
    self, Align2, Color32, CornerRadius, FontFamily, FontId, Id, Rect, RichText, Sense, Stroke,
    StrokeKind, TextStyle, TextWrapMode, Vec2, WidgetText,
};
use rappel_core::{ClearFilterField, FilterMode, Keybind, KeybindRegistration, Settings};

use crate::logo::Logo;
use crate::settings_form::{NumberField, SIZE_BUDGET_DECIMALS, SettingsForm};
use crate::view::{PANE_INSET, pill_width};
use crate::{ACCENT, BOLD_FONT_NAME, FILTER_ROW_HEIGHT, accent_fill, scroll_content_margin};

const CAPTURE_PLACEHOLDER: &str = "Press a key combination…";
const KEYBIND_FIELD_MAX_CHARS: f32 = 30.0;
const KEYBIND_FIELD_HEIGHT: f32 = 28.0;
const KEYBIND_FIELD_PADDING: f32 = 8.0;
const KEYBIND_FAILED_TEXT_INSET: f32 = 24.0;
const KEYBIND_REQUIRED_LABEL: &str = "Required";
const INFO_GLYPH: &str = "\u{f449}";
const INFO_HIT_SIZE: f32 = 16.0;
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
// Must stay the Filter row's height: both screens share one panel margin and
// draw their top band first, so the Done button centers on the gear only while
// the two bands are equal tall.
const HEADER_HEIGHT: f32 = FILTER_ROW_HEIGHT;
const HEADER_FONT_SIZE: f32 = 19.0;
const LOGO_PAINT_HEIGHT: f32 = 56.0;
// The gap between the Logo's right edge and the Settings title.
pub(crate) const HEADER_LOGO_GAP: f32 = 8.0;
// The air above a section header. It lives inside the header row because a
// spacer row cannot be shorter than the grid's 20 px minimum row height.
const SECTION_HEADER_PAD: f32 = 10.0;
// The step one setting row's label takes inside its section, matching the
// form's own inset from the panel margin so header and row read as two levels.
const SECTION_ROW_INDENT: f32 = PANE_INSET;
const GRID_SPACING: f32 = 8.0;
// Holds the longest setting label with its indent and info glyph, so the
// separate group grids line their controls up when stacked.
const LABEL_COLUMN_WIDTH: f32 = 240.0;
// Holds the label column and a number field with its unit.
const FIRST_GROUP_MIN_WIDTH: f32 = 365.0;
// Holds the label column and the widest segmented selector.
const SECOND_GROUP_MIN_WIDTH: f32 = 395.0;
// Holds the label column and the widest control or validation message.
const GROUP_MAX_WIDTH: f32 = 520.0;
const GROUP_GAP: f32 = 24.0;
// The gap between the keybind's label and its field when the field is below.
const KEYBIND_LABEL_GAP: f32 = 4.0;
const RESTORE_DEFAULTS_GAP: f32 = 36.0;

/// A setting label and the help text presented beside its info glyph.
#[derive(Clone, Copy)]
struct LabelHelp {
    label: &'static str,
    tooltip: &'static str,
}

const GLOBAL_KEYBIND: LabelHelp = LabelHelp {
    label: "Global Keybind",
    tooltip: "Global shortcut that summons or hides Rappel. Escape also hides Rappel.",
};
const INTERFACE_SCALE: LabelHelp = LabelHelp {
    label: "Interface Scale",
    tooltip: "Scales the whole interface relative to its default size.",
};
const LEFT_PANE_METADATA: LabelHelp = LabelHelp {
    label: "Left-Pane Metadata",
    tooltip: "Shows each entry's metadata line under its row in the left (history) pane.",
};
const LEFT_PANE_WIDTH: LabelHelp = LabelHelp {
    label: "Left-Pane Width",
    tooltip: "Width of the left (history) pane as a percentage of the window.",
};
const RIGHT_PANE_VISIBILITY: LabelHelp = LabelHelp {
    label: "Right-Pane Visibility",
    tooltip: "Shows or hides the details pane. Showing it again restores the previous left-pane width.",
};
const RIGHT_PANE_FORMAT_INVENTORY: LabelHelp = LabelHelp {
    label: "Right-Pane Format Inventory",
    tooltip: "Lists every recorded clipboard format in the right (details) pane.",
};
const RIGHT_PANE_LINE_NUMBERS: LabelHelp = LabelHelp {
    label: "Right-Pane Line Numbers",
    tooltip: "Shows a line-number gutter beside text entries in the right (details) pane.",
};
const WHITE_SPACE_HINTS: LabelHelp = LabelHelp {
    label: "White-Space Hints",
    tooltip: "Marks spaces and tabs in text entries in both left and right panes so whitespace is visible.",
};
const WINDOW_HEIGHT: LabelHelp = LabelHelp {
    label: "Window Height",
    tooltip: "Window height in logical pixels, independent of Interface Scale. Minimum 300 px.",
};
const WINDOW_WIDTH: LabelHelp = LabelHelp {
    label: "Window Width",
    tooltip: "Window width in logical pixels, independent of Interface Scale. Minimum 500 px.",
};
const FILTERING: LabelHelp = LabelHelp {
    label: "Filtering",
    tooltip: "\"Fuzzy\" matches characters in order and ranks by match quality. \"Substring\" matches the query as one contiguous run. Can be toggled with Ctrl+F from the main screen.",
};
const CLEAR_FILTER_FIELD: LabelHelp = LabelHelp {
    label: "Clear Filter Field",
    tooltip: "\"Always\" clears the filter when the window hides. \"On Selection\" keeps it across hide events and clears it when you select an entry.",
};
const AGE_WINDOW: LabelHelp = LabelHelp {
    label: "Age Window",
    tooltip: "Entries older than this many days are removed from history.",
};
const MAXIMUM_ENTRY_COUNT: LabelHelp = LabelHelp {
    label: "Maximum Entry Count",
    tooltip: "Most entries kept in history. Older entries are evicted beyond this count.",
};
const TOTAL_HISTORY_SIZE_BUDGET: LabelHelp = LabelHelp {
    label: "Total History Size Budget",
    tooltip: "Total size limit for stored history data (RAM usage).",
};

/// An intent reported by a settings widget; never a state change itself.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum SettingsEvent {
    Done,
    RestoreDefaults,
    Number(NumberField),
    Metadata(bool),
    RightPane(bool),
    RightPaneLineNumbers(bool),
    RightPaneInventory(bool),
    FilterMode(FilterMode),
    ClearFilterField(ClearFilterField),
    WhiteSpaceHints(bool),
    StartCapture,
    CancelCapture,
}

/// Everything the view needs for one frame, grouped to keep render calls short.
pub(crate) struct SettingsView<'a> {
    pub form: &'a mut SettingsForm,
    pub settings: &'a Settings,
    pub keybind: &'a Keybind,
    pub keybind_registration: KeybindRegistration,
    pub capturing: bool,
    pub right_visible: bool,
    pub header_logo: &'a mut Logo,
}

pub(crate) fn show(ui: &mut egui::Ui, view: SettingsView<'_>) -> Vec<SettingsEvent> {
    // The form's text is not reading material: nothing on this screen selects,
    // unlike the Details pane's Display text. The flag only governs labels, so
    // the number fields still select their digits while editing.
    ui.style_mut().interaction.selectable_labels = false;
    let mut events = Vec::new();
    header(ui, view.header_logo, &mut events);
    // The top inset the panes keep below the filter row, so both screens start
    // their content the same distance from their band.
    ui.add_space(PANE_INSET);
    egui::ScrollArea::vertical()
        .id_salt("rappel_settings_form")
        .auto_shrink([false, false])
        .content_margin(form_content_margin())
        .show(ui, |ui| {
            setting_groups(ui, view, &mut events);
        });
    // An outside click while capturing cancels only: return just that intent so
    // the same frame's other fall-through control events cannot also apply.
    if events.contains(&SettingsEvent::CancelCapture) {
        return vec![SettingsEvent::CancelCapture];
    }
    events
}

/// Where the keybind's capture field sits relative to its label.
#[derive(Clone, Copy)]
enum KeybindFieldPlacement {
    BesideLabel,
    BelowLabel,
}

/// The two groups' widths when both fit side by side at their minimum widths.
/// The first group takes any extra width before the second does.
fn side_by_side_widths(available: f32) -> Option<(f32, f32)> {
    if available < FIRST_GROUP_MIN_WIDTH + GROUP_GAP + SECOND_GROUP_MIN_WIDTH {
        return None;
    }
    let first = (available - GROUP_GAP - SECOND_GROUP_MIN_WIDTH).min(GROUP_MAX_WIDTH);
    let second = (available - GROUP_GAP - first).min(GROUP_MAX_WIDTH);
    Some((first, second))
}

/// Lays out the two groups of settings, with Restore defaults ending the
/// second: side by side when both fit, stacked otherwise.
fn setting_groups(ui: &mut egui::Ui, view: SettingsView<'_>, events: &mut Vec<SettingsEvent>) {
    let SettingsView {
        form,
        settings,
        keybind,
        keybind_registration,
        capturing,
        right_visible,
        header_logo: _,
    } = view;
    let origin = ui.cursor().min;
    let available = ui.available_width();
    let widths = side_by_side_widths(available);
    let side_by_side = widths.is_some();
    let (first_width, second_width) = widths.unwrap_or((available, available));
    let placement = if side_by_side {
        KeybindFieldPlacement::BelowLabel
    } else {
        KeybindFieldPlacement::BesideLabel
    };

    let keybind_rect = keybind_setting(
        ui,
        Rect::from_min_size(origin, Vec2::new(first_width, KEYBIND_FIELD_HEIGHT)),
        placement,
        |ui| keybind_field(ui, keybind, keybind_registration, capturing, events),
    );
    let first_origin = egui::pos2(origin.x, keybind_rect.bottom() + GRID_SPACING);
    let first = setting_group(
        ui,
        "rappel_settings_display_group",
        first_origin,
        first_width,
        |ui| {
            display_section(ui, form, settings, right_visible, events);
        },
    );
    let second_origin = if side_by_side {
        // Raised by its first header's own top gap, so that header is level
        // with the keybind's label.
        origin + Vec2::new(first_width + GROUP_GAP, -SECTION_HEADER_PAD)
    } else {
        egui::pos2(origin.x, first.bottom() + GRID_SPACING)
    };
    let second = setting_group(
        ui,
        "rappel_settings_history_group",
        second_origin,
        second_width,
        |ui| {
            filtering_section(ui, settings, events);
            history_limits_section(ui, form, events);
        },
    );
    let restore = restore_defaults(
        ui,
        egui::pos2(second_origin.x, second.bottom() + RESTORE_DEFAULTS_GAP),
        second_width,
        events,
    );
    // The raised second group starts above the form; counting that overhang
    // would lengthen the scrolled content past its last control.
    let used = keybind_rect.union(first).union(second).union(restore);
    ui.advance_cursor_after_rect(used.with_min_y(origin.y));
}

/// The Restore defaults button at `origin`, returning the rect it used.
fn restore_defaults(
    ui: &mut egui::Ui,
    origin: egui::Pos2,
    width: f32,
    events: &mut Vec<SettingsEvent>,
) -> Rect {
    let max_rect = Rect::from_min_size(origin, Vec2::new(width, BUTTON_HEIGHT));
    let mut restore = ui.new_child(egui::UiBuilder::new().max_rect(max_rect));
    if outlined_button(
        &mut restore,
        Id::unique("rappel_settings_defaults"),
        "Restore defaults",
    )
    .clicked()
    {
        events.push(SettingsEvent::RestoreDefaults);
    }
    restore.min_rect()
}

/// One group's label and control grid at `origin`, returning the rect it used.
/// Its explicit scope id keeps the grid's sizes and the keyboard focus when a
/// window or scale change moves the group between the two arrangements.
fn setting_group(
    ui: &mut egui::Ui,
    id: &str,
    origin: egui::Pos2,
    width: f32,
    add_rows: impl FnOnce(&mut egui::Ui),
) -> Rect {
    let bottom = ui.max_rect().bottom().max(origin.y);
    let max_rect = Rect::from_min_max(origin, egui::pos2(origin.x + width, bottom));
    let mut group = ui.new_child(
        egui::UiBuilder::new()
            .scope_id(Id::unique(id))
            .max_rect(max_rect),
    );
    egui::Grid::new("grid")
        .num_columns(2)
        .striped(false)
        .spacing(Vec2::splat(GRID_SPACING))
        .show(&mut group, add_rows);
    group.min_rect()
}

/// The keybind's label and field, returning the rect they used: the field sits
/// beside the label in `row`, or below it so that its width does not widen the
/// group. The label's explicit scope id keeps its info icon's focus across the
/// two placements.
fn keybind_setting(
    ui: &mut egui::Ui,
    row: Rect,
    placement: KeybindFieldPlacement,
    add_field: impl FnOnce(&mut egui::Ui),
) -> Rect {
    let (label_height, field_origin) = match placement {
        KeybindFieldPlacement::BelowLabel => (
            PILL_HEIGHT,
            row.min + Vec2::new(0.0, PILL_HEIGHT + KEYBIND_LABEL_GAP),
        ),
        KeybindFieldPlacement::BesideLabel => (
            row.height(),
            row.min + Vec2::new(LABEL_COLUMN_WIDTH + GRID_SPACING, 0.0),
        ),
    };
    let mut label = ui.new_child(
        egui::UiBuilder::new()
            .scope_id(Id::unique("rappel_settings_keybind_label"))
            .max_rect(Rect::from_min_size(
                row.min,
                Vec2::new(LABEL_COLUMN_WIDTH, label_height),
            ))
            .layout(egui::Layout::left_to_right(egui::Align::Center)),
    );
    label_with_help(
        &mut label,
        RichText::new(GLOBAL_KEYBIND.label).strong(),
        GLOBAL_KEYBIND,
    );
    let field_rect = Rect::from_min_max(
        field_origin,
        egui::pos2(row.right(), field_origin.y + KEYBIND_FIELD_HEIGHT),
    );
    let mut field = ui.new_child(egui::UiBuilder::new().max_rect(field_rect));
    add_field(&mut field);
    label.min_rect().union(field.min_rect())
}

fn display_section(
    ui: &mut egui::Ui,
    form: &mut SettingsForm,
    settings: &Settings,
    right_visible: bool,
    events: &mut Vec<SettingsEvent>,
) {
    section_header(ui, "Display", None, |_| {});

    number(ui, form, NumberField::InterfaceScalePercent, "%", events);
    ui.end_row();

    setting_row_label(ui, LEFT_PANE_METADATA);
    if let Some(visible) = segmented_selector(
        ui,
        Id::unique("rappel_settings_metadata"),
        &[(true, "Show"), (false, "Hide")],
        settings.left_pane_metadata,
    ) {
        events.push(SettingsEvent::Metadata(visible));
    }
    ui.end_row();

    number(ui, form, NumberField::LeftPanePercent, "%", events);
    ui.end_row();

    setting_row_label(ui, RIGHT_PANE_VISIBILITY);
    if let Some(visible) = segmented_selector(
        ui,
        Id::unique("rappel_settings_right_pane"),
        &[(true, "Show"), (false, "Hide")],
        right_visible,
    ) {
        events.push(SettingsEvent::RightPane(visible));
    }
    ui.end_row();

    setting_row_label(ui, RIGHT_PANE_FORMAT_INVENTORY);
    if let Some(visible) = segmented_selector(
        ui,
        Id::unique("rappel_settings_right_pane_inventory"),
        &[(true, "Show"), (false, "Hide")],
        settings.right_pane_inventory,
    ) {
        events.push(SettingsEvent::RightPaneInventory(visible));
    }
    ui.end_row();

    setting_row_label(ui, RIGHT_PANE_LINE_NUMBERS);
    if let Some(visible) = segmented_selector(
        ui,
        Id::unique("rappel_settings_right_pane_line_numbers"),
        &[(true, "Show"), (false, "Hide")],
        settings.right_pane_line_numbers,
    ) {
        events.push(SettingsEvent::RightPaneLineNumbers(visible));
    }
    ui.end_row();

    setting_row_label(ui, WHITE_SPACE_HINTS);
    if let Some(hints) = segmented_selector(
        ui,
        Id::unique("rappel_settings_white_space_hints"),
        &[(true, "Show"), (false, "Hide")],
        settings.white_space_hints,
    ) {
        events.push(SettingsEvent::WhiteSpaceHints(hints));
    }
    ui.end_row();

    number(ui, form, NumberField::WindowHeight, "px", events);
    ui.end_row();
    number(ui, form, NumberField::WindowWidth, "px", events);
    ui.end_row();
}

fn filtering_section(ui: &mut egui::Ui, settings: &Settings, events: &mut Vec<SettingsEvent>) {
    section_header(ui, FILTERING.label, Some(FILTERING), |ui| {
        if let Some(mode) = segmented_selector(
            ui,
            Id::unique("rappel_settings_filter_mode"),
            &[
                (FilterMode::Fuzzy, "Fuzzy"),
                (FilterMode::Substring, "Substring"),
            ],
            settings.filter_mode,
        ) {
            events.push(SettingsEvent::FilterMode(mode));
        }
    });

    setting_row_label(ui, CLEAR_FILTER_FIELD);
    if let Some(choice) = segmented_selector(
        ui,
        Id::unique("rappel_settings_clear_filter_field"),
        &[
            (ClearFilterField::Always, "Always"),
            (ClearFilterField::OnSelection, "On Selection"),
        ],
        settings.clear_filter_field,
    ) {
        events.push(SettingsEvent::ClearFilterField(choice));
    }
    ui.end_row();
}

fn history_limits_section(
    ui: &mut egui::Ui,
    form: &mut SettingsForm,
    events: &mut Vec<SettingsEvent>,
) {
    section_header(ui, "History Limits", None, |_| {});

    number(ui, form, NumberField::AgeWindowDays, "days", events);
    ui.end_row();
    number(ui, form, NumberField::MaxEntries, "", events);
    ui.end_row();
    number(ui, form, NumberField::SizeBudgetMib, "MiB", events);
    ui.end_row();
}

fn logo_paint_width() -> f32 {
    let [logical_width, logical_height] = Logo::logical_size();
    LOGO_PAINT_HEIGHT * logical_width / logical_height
}

/// The full-width band above the form: the Logo, screen title and Done button.
fn header(ui: &mut egui::Ui, header_logo: &mut Logo, events: &mut Vec<SettingsEvent>) {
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
            // The Logo and title are one lockup, separated only by the
            // header's fixed gap.
            ui.spacing_mut().item_spacing.x = 0.0;
            let logo_width = logo_paint_width();
            let pixels_per_point = ui.ctx().pixels_per_point();
            if header_logo
                .ensure_texture(
                    ui.ctx(),
                    [logo_width, LOGO_PAINT_HEIGHT],
                    f64::from(pixels_per_point),
                )
                .is_ok()
            {
                // The slot holds only the band's height so the taller painted
                // Logo cannot grow the row or move the Done button.
                let (_, slot) = ui.allocate_space(Vec2::new(logo_width, HEADER_HEIGHT));
                let image_rect =
                    Rect::from_center_size(slot.center(), Vec2::new(logo_width, LOGO_PAINT_HEIGHT));
                header_logo.paint(ui.painter(), image_rect, 1.0);
            }
            ui.add_space(HEADER_LOGO_GAP);
            ui.label(
                RichText::new("Settings")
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

/// One setting row's label cell, indented by the section row step; the nested
/// horizontal scope is what makes the leading space legal inside the grid.
fn setting_row_label(ui: &mut egui::Ui, help: LabelHelp) {
    ui.horizontal(|ui| {
        ui.set_min_width(LABEL_COLUMN_WIDTH);
        ui.add_space(SECTION_ROW_INDENT);
        label_with_help(ui, help.label, help);
    });
}

/// Paints a label followed by its inline info glyph and tooltip.
fn label_with_help(ui: &mut egui::Ui, label: impl Into<egui::WidgetText>, help: LabelHelp) {
    ui.spacing_mut().item_spacing.x = INLINE_GAP;
    ui.label(label);
    info_icon(ui, help.tooltip);
}

/// Paints the info glyph in the weak text colour after its label text. It is
/// a keyboard focus stop: focusing it paints the glyph in the accent colour and
/// opens its tooltip immediately, while pointer hover keeps the weak colour and
/// the delayed tooltip.
fn info_icon(ui: &mut egui::Ui, tooltip: &str) {
    let (id, rect) = ui.allocate_space(Vec2::splat(INFO_HIT_SIZE));
    let response = ui.interact(rect, id, Sense::focusable_noninteractive());
    let color = if response.has_focus() {
        ACCENT
    } else {
        ui.visuals().weak_text_color()
    };
    ui.painter().text(
        rect.center(),
        Align2::CENTER_CENTER,
        INFO_GLYPH,
        TextStyle::Body.resolve(ui.style()),
        color,
    );
    if response.has_focus() {
        egui::Tooltip::for_widget(&response).show(|ui| {
            ui.set_max_width(ui.spacing().tooltip_width);
            ui.add(egui::Label::new(tooltip));
        });
    } else {
        response.on_hover_text(tooltip);
    }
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
fn section_header(
    ui: &mut egui::Ui,
    title: &str,
    help: Option<LabelHelp>,
    control: impl FnOnce(&mut egui::Ui),
) {
    header_cell(ui, |ui| {
        ui.allocate_ui_with_layout(
            Vec2::new(ui.available_width(), PILL_HEIGHT),
            egui::Layout::left_to_right(egui::Align::Center),
            |ui| {
                let title = RichText::new(title).strong();
                if let Some(help) = help {
                    label_with_help(ui, title, help);
                } else {
                    ui.label(title);
                }
            },
        );
    });
    header_cell(ui, control);
    ui.end_row();
}

/// The keybind's capture field, at most 30 characters wide. A failed keybind's
/// "Required" message sits to the right of the field, which narrows to keep the
/// message in view; text too long for the field is elided.
fn keybind_field(
    ui: &mut egui::Ui,
    keybind: &Keybind,
    registration: KeybindRegistration,
    capturing: bool,
    events: &mut Vec<SettingsEvent>,
) {
    let font = FontId::proportional(13.0);
    let failed = registration == KeybindRegistration::Failed;
    let required = failed && !capturing;
    // The bundled font is monospaced, so one glyph measures every character.
    let char_width = ui
        .painter()
        .fonts_mut(|fonts| fonts.glyph_width(&font, 'M'));
    let message_width = if required {
        KEYBIND_FIELD_PADDING + KEYBIND_REQUIRED_LABEL.chars().count() as f32 * char_width
    } else {
        0.0
    };
    let max_width = KEYBIND_FIELD_MAX_CHARS * char_width + 2.0 * KEYBIND_FIELD_PADDING;
    let width = max_width.min((ui.available_width() - message_width).max(0.0));
    let rect = Rect::from_min_size(ui.cursor().min, Vec2::new(width, KEYBIND_FIELD_HEIGHT));
    let response = ui.interact(rect, Id::unique("rappel_settings_keybind"), Sense::click());
    ui.advance_cursor_after_rect(rect.with_max_x(rect.right() + message_width));
    let stroke = if capturing || response.has_focus() || response.hovered() {
        Stroke::new(1.0, ACCENT)
    } else {
        ui.visuals().widgets.inactive.bg_stroke
    };
    ui.painter()
        .rect_filled(rect, 4.0, ui.visuals().widgets.inactive.weak_bg_fill);
    ui.painter()
        .rect_stroke(rect, 4.0, stroke, StrokeKind::Inside);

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
    let text_inset = if required {
        KEYBIND_FAILED_TEXT_INSET
    } else {
        KEYBIND_FIELD_PADDING
    };
    let galley = WidgetText::from(text).into_galley(
        ui,
        Some(TextWrapMode::Truncate),
        (width - text_inset - KEYBIND_FIELD_PADDING).max(0.0),
        font.clone(),
    );
    let text_pos = rect.left_center() + Vec2::new(text_inset, -galley.size().y / 2.0);
    ui.painter().galley(text_pos, galley, text_color);
    if required {
        ui.painter().text(
            rect.left_center() + Vec2::new(KEYBIND_FIELD_PADDING, 0.0),
            Align2::LEFT_CENTER,
            "!",
            font.clone(),
            Color32::RED,
        );
        ui.painter().text(
            rect.right_center() + Vec2::new(KEYBIND_FIELD_PADDING, 0.0),
            Align2::LEFT_CENTER,
            KEYBIND_REQUIRED_LABEL,
            font,
            Color32::RED,
        );
    }
    if response.clicked() {
        events.push(SettingsEvent::StartCapture);
    }
    if capturing
        && response.clicked_elsewhere()
        && ui.ctx().input(|input| input.pointer.primary_clicked())
    {
        events.push(SettingsEvent::CancelCapture);
    }
}

fn number(
    ui: &mut egui::Ui,
    form: &mut SettingsForm,
    field: NumberField,
    unit: &str,
    events: &mut Vec<SettingsEvent>,
) {
    setting_row_label(ui, label_help_for(field));
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing.x = INLINE_GAP;
        let response = ui
            .scope(|ui| {
                let id = ui.next_auto_id();
                let focused = ui.memory(|m| m.has_focus(id));
                // The active text-edit frame outlines itself in the selection
                // colour and fills itself with the extreme background. Zero only
                // that outline's width so selected digits keep the theme's
                // selection colour while the field paints its own accent focus
                // border, and keep the field's pre-focus fill: the hovered fill
                // while the pointer rests over it, the inactive fill otherwise.
                if focused {
                    ui.visuals_mut().selection.stroke.width = 0.0;
                    let fill = if pointer_over_widget(ui, id) {
                        ui.visuals().widgets.hovered.weak_bg_fill
                    } else {
                        ui.visuals().widgets.inactive.weak_bg_fill
                    };
                    ui.visuals_mut().text_edit_bg_color = Some(fill);
                } else {
                    // Hovering keeps the stock hovered fill but outlines the field
                    // in the accent, matching the focused border. Pressing the
                    // unfocused button drops back to the pre-hover inactive fill
                    // and keeps the accent border rather than the theme's active
                    // fill and outline.
                    let (stroke, corner_radius) = accent_field_border(ui);
                    let inactive_fill = ui.visuals().widgets.inactive.weak_bg_fill;
                    ui.visuals_mut().widgets.hovered.bg_stroke = stroke;
                    ui.visuals_mut().widgets.hovered.corner_radius = corner_radius;
                    ui.visuals_mut().widgets.active.weak_bg_fill = inactive_fill;
                    ui.visuals_mut().widgets.active.bg_stroke = stroke;
                    ui.visuals_mut().widgets.active.corner_radius = corner_radius;
                }
                let input = match form.draft_mut(field) {
                    Some(draft) => {
                        capped(egui::DragValue::new(draft), SettingsForm::input_cap(field))
                    }
                    None => size_budget_input(form.size_budget_draft_mut()),
                };
                let response = ui.add(
                    input
                        .speed(0.0)
                        .min_size(Vec2::new(NUMBER_FIELD_WIDTH, 0.0)),
                );
                if focused {
                    paint_accent_focus_border(ui, response.rect);
                }
                // DragValue sets a resize cursor on its button mode even at zero
                // speed. Keep the default arrow while unfocused; focused editing
                // keeps egui's text cursor.
                if focused {
                    response
                } else {
                    response.on_hover_and_drag_cursor(egui::CursorIcon::Default)
                }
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

/// The accent border shared by a hovered and a focused number field: the
/// active widget's stroke width and corner radius.
fn accent_field_border(ui: &egui::Ui) -> (Stroke, CornerRadius) {
    let active = ui.visuals().widgets.active;
    (
        Stroke::new(active.bg_stroke.width, ACCENT),
        active.corner_radius,
    )
}

/// Whether the pointer rests over the widget `id`, read from its previous-frame
/// rect because its response is not known until after the widget is added.
fn pointer_over_widget(ui: &egui::Ui, id: Id) -> bool {
    ui.ctx()
        .read_response(id)
        .is_some_and(|previous| ui.rect_contains_pointer(previous.rect))
}

/// Paints the field's single rounded focus border in the accent colour.
fn paint_accent_focus_border(ui: &egui::Ui, rect: Rect) {
    let (stroke, corner_radius) = accent_field_border(ui);
    ui.painter()
        .rect_stroke(rect, corner_radius, stroke, StrokeKind::Inside);
}

/// Input above the cap is clamped to it rather than shown as out of range.
fn capped(input: egui::DragValue<'_>, cap: Option<i64>) -> egui::DragValue<'_> {
    match cap {
        Some(cap) => input.range(i64::MIN..=cap),
        None => input,
    }
}

/// Shows only the decimals a budget needs, so 256 MiB reads `256`, not `256.00`.
fn size_budget_input(draft: &mut f64) -> egui::DragValue<'_> {
    egui::DragValue::new(draft)
        .max_decimals(SIZE_BUDGET_DECIMALS)
        .custom_formatter(|value, _| {
            egui::emath::format_with_decimals_in_range(value, 0..=SIZE_BUDGET_DECIMALS)
        })
}

fn label_help_for(field: NumberField) -> LabelHelp {
    match field {
        NumberField::LeftPanePercent => LEFT_PANE_WIDTH,
        NumberField::WindowWidth => WINDOW_WIDTH,
        NumberField::WindowHeight => WINDOW_HEIGHT,
        NumberField::MaxEntries => MAXIMUM_ENTRY_COUNT,
        NumberField::SizeBudgetMib => TOTAL_HISTORY_SIZE_BUDGET,
        NumberField::AgeWindowDays => AGE_WINDOW,
        NumberField::InterfaceScalePercent => INTERFACE_SCALE,
    }
}

/// One segment of a segmented selector: its label and whether the container
/// paints it lit.
struct Segment {
    label: &'static str,
    lit: bool,
}

/// The corner rounding of a lit segment's fill: its outer end follows the
/// container's capsule curve while the edges where options meet stay square,
/// so the fill reaches the outline with no gap.
fn segment_fill_radius(index: usize, count: usize) -> CornerRadius {
    let outer = (PILL_HEIGHT / 2.0) as u8;
    let mut radius = CornerRadius::ZERO;
    if index == 0 {
        radius.nw = outer;
        radius.sw = outer;
    }
    if index + 1 == count {
        radius.ne = outer;
        radius.se = outer;
    }
    radius
}

/// The shared segmented painting: one rounded container holds the segments as
/// adjacent cells, with no gap between them, and reports the index of the
/// segment that was clicked. A lit segment's accent fill spans its whole cell,
/// flush with the container's outline, rounding only its outer end; the others
/// show accent text on the container's transparent fill. Hovering or focusing
/// an unlit segment fills its cell with the accent's translucent hover fill,
/// rounding only its outer end like the lit segment. Each segment is its own
/// click widget, so Tab order and Space/Enter behave as they do with the pills.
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
            ui.painter()
                .rect_filled(cell, segment_fill_radius(index, segments.len()), ACCENT);
        } else if response.hovered() || response.has_focus() {
            // The hovered or focused segment's cell fills with the accent's
            // translucent hover fill — the same feedback the pills gave on hover.
            ui.painter().rect_filled(
                cell,
                segment_fill_radius(index, segments.len()),
                accent_fill(),
            );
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
