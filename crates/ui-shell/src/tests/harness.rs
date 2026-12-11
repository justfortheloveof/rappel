//! Render one frame, read the painted shapes and copy commands.

use std::time::Duration;

use eframe::egui::{
    Color32, Event, Modifiers, OutputCommand, PointerButton, Pos2, RawInput, Shape, pos2,
};

use rappel_core::{Capture, LeftPaneMetadata, RecencyTime, Settings, SettingsKeeper};

use crate::layout::{PANEL_MARGIN, pane_layout, panes_width};
use crate::{UiShell, install_fonts, install_input_options};

use super::window_rect;

/// One painted text shape: its full text, painted centre, top edge, galley
/// width and effective glyph colour, for geometry and colour assertions.
#[derive(Clone)]
pub(super) struct PaintedText {
    pub(super) text: String,
    pub(super) centre: Pos2,
    /// The top edge of the galley, in screen coordinates: the top of its
    /// first visual row.
    pub(super) top: f32,
    pub(super) width: f32,
    pub(super) colour: Color32,
}

/// Every text shape the frame painted. The root ui paints into the
/// background layer, so this sees all panel content.
fn painted_texts(ui: &mut eframe::egui::Ui) -> Vec<PaintedText> {
    let mut texts = Vec::new();
    ui.painter().for_each_shape(|clipped| {
        if let Shape::Text(shape) = &clipped.shape {
            // A colour-less RichText paints in the style colour, which the
            // shape carries as its fallback; an explicit colour wins.
            let colour = shape
                .galley
                .job
                .sections
                .first()
                .map(|section| {
                    if section.format.color == Color32::PLACEHOLDER {
                        shape.fallback_color
                    } else {
                        section.format.color
                    }
                })
                .unwrap_or(Color32::PLACEHOLDER);
            // The galley rect is shape-local, so the pos translates it.
            let centre = shape.galley.rect.center();
            texts.push(PaintedText {
                text: shape.galley.job.text.clone(),
                centre: pos2(shape.pos.x + centre.x, shape.pos.y + centre.y),
                top: shape.pos.y + shape.galley.rect.top(),
                width: shape.galley.size().x,
                colour,
            });
        }
    });
    texts
}

/// A fresh context with the bundled faces, so the gear glyph resolves,
/// and the app's input options, so click qualification matches production.
pub(super) fn frame_context() -> eframe::egui::Context {
    let ctx = eframe::egui::Context::default();
    install_fonts(&ctx);
    install_input_options(&ctx);
    ctx
}

/// Renders one frame of the shell in an 800x600 window carrying the given
/// events, and reports the frame's painted text shapes.
pub(super) fn render_frame(
    shell: &mut UiShell,
    ctx: &eframe::egui::Context,
    events: Vec<Event>,
) -> Vec<PaintedText> {
    render_frame_at_time(shell, ctx, events, None)
}

/// Renders one frame at the given clock instant, so a press's hold is
/// measured against a known start. `None` lets egui advance its own clock
/// by `predicted_dt`, as the platform does between frames.
pub(super) fn render_frame_at_time(
    shell: &mut UiShell,
    ctx: &eframe::egui::Context,
    events: Vec<Event>,
    time: Option<f64>,
) -> Vec<PaintedText> {
    let raw = RawInput {
        screen_rect: Some(window_rect()),
        events,
        time,
        ..Default::default()
    };
    let mut texts = Vec::new();
    let output = ctx.run_ui(raw, |ui| {
        shell.ui(ui);
        texts.extend(painted_texts(ui));
    });
    output.drop_without_applying_deltas();
    texts
}

pub(super) fn find_text<'a>(texts: &'a [PaintedText], content: &str) -> &'a PaintedText {
    texts
        .iter()
        .find(|text| text.text == content)
        .unwrap_or_else(|| panic!("no painted text named {content:?}"))
}

/// The one painted text named `content` on the Details pane side of the
/// panes' split, read from `texts`.
pub(super) fn find_details_text<'a>(
    texts: &'a [PaintedText],
    shell: &UiShell,
    content: &str,
) -> &'a PaintedText {
    let split_x = panes_split_x(shell);
    texts
        .iter()
        .find(|text| text.text == content && text.centre.x > split_x)
        .unwrap_or_else(|| panic!("the Details pane paints no text named {content:?}"))
}

/// The height of a painted galley: its centre sits half its height below its
/// top edge, so twice that offset is the height.
pub(super) fn galley_height(painted: &PaintedText) -> f32 {
    2.0 * (painted.centre.y - painted.top)
}

/// The one painted text shape named `content`, read from a fresh frame.
pub(super) fn painted_text(
    shell: &mut UiShell,
    ctx: &eframe::egui::Context,
    content: &str,
) -> PaintedText {
    find_text(&render_frame(shell, ctx, Vec::new()), content).clone()
}

pub(super) fn click_at(pos: Pos2) -> Vec<Event> {
    vec![
        Event::PointerMoved(pos),
        Event::PointerButton {
            pos,
            button: PointerButton::Primary,
            pressed: true,
            modifiers: Modifiers::NONE,
        },
        Event::PointerButton {
            pos,
            button: PointerButton::Primary,
            pressed: false,
            modifiers: Modifiers::NONE,
        },
    ]
}

/// The events of one frame carrying a press at `pos`, the first frame of a
/// drag.
pub(super) fn press_at(pos: Pos2) -> Vec<Event> {
    vec![
        Event::PointerMoved(pos),
        Event::PointerButton {
            pos,
            button: PointerButton::Primary,
            pressed: true,
            modifiers: Modifiers::NONE,
        },
    ]
}

/// The events of one frame carrying a release at `pos`, the last frame of a
/// drag.
pub(super) fn release_at(pos: Pos2) -> Vec<Event> {
    vec![Event::PointerButton {
        pos,
        button: PointerButton::Primary,
        pressed: false,
        modifiers: Modifiers::NONE,
    }]
}

/// Renders one frame carrying the given events, and reports the texts egui
/// asked the platform to copy, in frame order. A copy command is what the
/// system clipboard receives.
pub(super) fn copied_texts(
    shell: &mut UiShell,
    ctx: &eframe::egui::Context,
    events: Vec<Event>,
) -> Vec<String> {
    let raw = RawInput {
        screen_rect: Some(window_rect()),
        events,
        ..Default::default()
    };
    let output = ctx.run_ui(raw, |ui| {
        shell.ui(ui);
    });
    let copied: Vec<String> = output
        .platform_output
        .commands
        .iter()
        .filter_map(|command| match command {
            OutputCommand::CopyText(text) => Some(text.clone()),
            _ => None,
        })
        .collect();
    output.drop_without_applying_deltas();
    copied
}

/// The x where the left pane ends, from the shell's own pane geometry, so
/// tests can tell the two panes' painted text apart.
pub(super) fn panes_split_x(shell: &UiShell) -> f32 {
    PANEL_MARGIN
        + pane_layout(
            panes_width(window_rect().width()),
            shell.keeper.values().left_pane_percent,
        )
        .left
}

/// A shell with the one given entry captured and highlighted, under the
/// default settings: white-space hints Visible, the Details pane's
/// line-number gutter on, no metadata lines.
pub(super) fn shell_with_marked_entry(text: &str) -> UiShell {
    shell_with_marked_entry_and_settings(text, Settings::default())
}

/// A shell with the one given entry captured and highlighted, under the
/// given settings.
pub(super) fn shell_with_marked_entry_and_settings(text: &str, settings: Settings) -> UiShell {
    let mut shell = UiShell::new(SettingsKeeper::new(settings, None));
    shell.first_frame = false;
    shell
        .picker
        .capture(Capture::new(text, RecencyTime::new(Duration::from_secs(1))));
    shell.picker.highlight_rank(0);
    shell
}

/// Two entries and the newest highlighted, with the History pane's
/// metadata line on. The Details pane shows its metadata line whenever an
/// entry is highlighted.
pub(super) fn shell_with_entry_metadata() -> UiShell {
    let settings = Settings {
        left_pane_metadata: LeftPaneMetadata::all(),
        ..Settings::default()
    };
    let mut shell = UiShell::new(SettingsKeeper::new(settings, None));
    shell.first_frame = false;
    shell.picker.capture(Capture::new(
        "alpha",
        RecencyTime::new(Duration::from_secs(1)),
    ));
    shell.picker.capture(Capture::new(
        "beta",
        RecencyTime::new(Duration::from_secs(2)),
    ));
    shell.picker.highlight_rank(0);
    shell
}
