//! The shared painting of buttons, segmented selectors and input fields.
//!
//! They take the history pane's Highlight aura as their glow and the accent as
//! their fill, so everything lit in the interface reads as one material.
//! Widgets report their response and hold no policy.

use eframe::egui::{
    self, Align2, Color32, FontId, Id, Mesh, Rect, Rgba, Sense, Shape, Stroke, StrokeKind, Vec2,
    epaint::RectShape,
};

use crate::view::{HIGHLIGHT_AURA_GLOWS, HIGHLIGHT_CORNER_RADIUS, pill_width, tone_at};
use crate::{ACCENT, GEAR_FONT_SIZE, GEAR_GLYPH, GEAR_SIZE, GEAR_X_OFFSET};

pub(crate) const BUTTON_HEIGHT: f32 = 28.0;
const BUTTON_FONT_SIZE: f32 = 12.0;
const BUTTON_CHAR_WIDTH: f32 = 7.2;
const BUTTON_PADDING: f32 = 24.0;
const BUTTON_FOCUS_MARGIN: f32 = 3.0;
/// The height of a segmented selector. A header title that shares its row with
/// one takes the same height, so the two keep one centre line.
pub(crate) const PILL_HEIGHT: f32 = 20.0;
const PILL_FONT_SIZE: f32 = 11.0;
const PILL_FOCUS_MARGIN: f32 = 2.0;
const FOCUS_RING_WIDTH: f32 = 2.0;

const HOVER_SECONDS: f32 = 0.18;
/// A press shows almost at once, so a quick click is still seen, and lets go
/// more slowly.
const PRESS_SECONDS: f32 = 0.03;
const RELEASE_SECONDS: f32 = 0.2;

/// A lit segment's fill alpha, out of 255; the buttons' fills derive from it.
const LIT_ALPHA: f32 = 190.0;
/// A primary button's fill alpha before the pointer reaches it.
const REST_ALPHA: f32 = LIT_ALPHA * 0.72;
/// The alpha of the fill that slides over a hovered button.
const HOVER_ALPHA: f32 = LIT_ALPHA * 1.12;
/// How lit a button is at rest when it is not the primary action.
const SECONDARY_REST: f32 = 0.5;
/// The fill alpha a held button gains.
const PRESS_ALPHA: f32 = 45.0;
/// The gear's fill stays faint so its accent glyph stands out.
const GEAR_ALPHA: f32 = 48.0;
const GEAR_PRESS_ALPHA: f32 = 25.0;
/// How far hovering moves the gear's glyph from the accent towards the ink.
const GEAR_HOVER_LIFT: f32 = 0.55;
/// The outline that marks a held gear, whose faint fill barely shows a shade.
const GEAR_PRESS_OUTLINE: Stroke = Stroke {
    width: 1.5,
    color: ACCENT,
};
/// The black shade over a held button, and the points it shrinks by per side.
const PRESS_SHADE_ALPHA: f32 = 45.0;
const PRESS_SHRINK: f32 = 1.5;
const PRESS_DROP: f32 = 1.0;

/// The light along a fill's top edge: its peak alpha, and how far its tone is
/// lightened from the accent towards white.
const SHEEN_ALPHA: f32 = 140.0;
const SHEEN_LIFT: f32 = 0.2;
const RESTING_SHEEN: f32 = 0.7;

const HALO_ALPHA: f32 = 89.0;
const HALO_BLUR: f32 = 11.0;
const BUTTON_HALO: f32 = 0.55;
const HOVERED_BUTTON_HALO: f32 = 1.5;
/// The inner glow's strength relative to the Highlight aura's.
const LIT_GLOW: f32 = 1.5;
/// The inner glow that outlines a resting selector or field.
const TRACK_GLOW: f32 = 1.6;

/// How strongly a hovered but unselected control lights up.
const HOVER_LEVEL: f32 = 0.45;
const SEGMENT_HOVER_ALPHA: f32 = 54.0;
const SEGMENT_PRESS_ALPHA: f32 = 50.0;
/// A focused field's fill alpha: low enough to keep its text and selected
/// digits legible.
const FIELD_ALPHA: f32 = 88.0;
const FIELD_SHEEN: f32 = 0.5;
const FIELD_FOCUS_EDGE_ALPHA: f32 = 200.0;

/// Primary means the screen's main action, which is fully lit at rest.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum ButtonTreatment {
    Primary,
    Secondary,
}

impl ButtonTreatment {
    fn rest(self) -> f32 {
        match self {
            Self::Primary => 1.0,
            Self::Secondary => SECONDARY_REST,
        }
    }
}

/// One segment of a segmented selector: its label and whether it is lit.
pub(crate) struct Segment {
    pub label: &'static str,
    pub lit: bool,
}

/// What a button's fill and glow paint this frame.
#[derive(Clone, Copy)]
struct ButtonPaint {
    /// How lit the button is at rest, from 0 to 1.
    rest: f32,
    rest_alpha: f32,
    /// The alpha of the fill that slides in on hover.
    hover_alpha: f32,
    /// The hover and press transitions, from 0 to 1.
    hover: f32,
    press: f32,
}

impl ButtonPaint {
    /// The button's rect, slightly smaller and lower while it is held.
    fn face(&self, rect: Rect) -> Rect {
        rect.shrink(PRESS_SHRINK * self.press)
            .translate(Vec2::new(0.0, PRESS_DROP * self.press))
    }

    fn shapes(&self, face: Rect, panel_fill: Color32) -> Vec<Shape> {
        let mut shapes = Vec::new();
        let halo_strength = BUTTON_HALO * lerp(self.rest, HOVERED_BUTTON_HALO, self.hover);
        halo(&mut shapes, face, panel_fill, halo_strength);
        fill(
            &mut shapes,
            face,
            self.rest_alpha,
            RESTING_SHEEN * self.rest,
        );
        fill(
            &mut shapes,
            slide_from_left(face, self.hover),
            self.hover_alpha,
            1.0,
        );
        inner_glow(
            &mut shapes,
            face,
            LIT_GLOW * lerp(self.rest, 1.0, self.hover),
        );
        if self.press > 0.0 {
            shapes.push(Shape::rect_filled(
                face,
                HIGHLIGHT_CORNER_RADIUS,
                tone(Color32::BLACK, PRESS_SHADE_ALPHA * self.press),
            ));
        }
        shapes
    }

    /// The label's ink, following the fill as it slides in.
    fn label_ink(&self, quiet: Color32, panel_fill: Color32) -> Color32 {
        // The sliding fill lies over the resting one, so their alphas compound.
        let both = 255.0 - (255.0 - self.rest_alpha) * (255.0 - self.hover_alpha) / 255.0;
        quiet
            .lerp_to_gamma(ink_over(panel_fill, self.rest_alpha), self.rest)
            .lerp_to_gamma(ink_over(panel_fill, both), self.hover)
    }
}

/// A text button allocated through the layout, so a wrapping row can move it.
pub(crate) fn text_button(
    ui: &mut egui::Ui,
    id: Id,
    label: &str,
    treatment: ButtonTreatment,
) -> egui::Response {
    let width = label.chars().count() as f32 * BUTTON_CHAR_WIDTH + BUTTON_PADDING;
    let (_, rect) = ui.allocate_space(Vec2::new(width, BUTTON_HEIGHT));
    let response = ui.interact(rect, id, Sense::click());
    let (hover, press) = button_transitions(ui, &response);
    let rest = treatment.rest();
    let paint = ButtonPaint {
        rest,
        rest_alpha: REST_ALPHA * rest,
        hover_alpha: (HOVER_ALPHA + PRESS_ALPHA * press).min(255.0),
        hover,
        press,
    };
    let panel_fill = ui.visuals().panel_fill;
    let face = paint.face(rect);
    ui.painter().extend(paint.shapes(face, panel_fill));
    if response.has_focus() {
        focus_ring(ui, rect, BUTTON_FOCUS_MARGIN);
    }
    ui.painter().text(
        face.center(),
        Align2::CENTER_CENTER,
        label,
        FontId::proportional(BUTTON_FONT_SIZE),
        paint.label_ink(ui.visuals().widgets.inactive.fg_stroke.color, panel_fill),
    );
    response
}

/// The gear button, `GEAR_SIZE` square: the accent glyph on a faint fill,
/// lightening on hover. `focused` comes from the caller because the gear takes
/// clicks only and never holds egui focus.
pub(crate) fn gear_button(ui: &egui::Ui, rect: Rect, id: Id, focused: bool) -> egui::Response {
    debug_assert_eq!(rect.size(), Vec2::splat(GEAR_SIZE));
    let response = ui.interact(rect, id, Sense::CLICK);
    let (hover, press) = button_transitions(ui, &response);
    let paint = ButtonPaint {
        rest: SECONDARY_REST,
        rest_alpha: GEAR_ALPHA,
        hover_alpha: GEAR_ALPHA + GEAR_PRESS_ALPHA * press,
        hover,
        press,
    };
    let panel_fill = ui.visuals().panel_fill;
    let face = paint.face(rect);
    let mut shapes = paint.shapes(face, panel_fill);
    if press > 0.0 {
        shapes.push(Shape::rect_stroke(
            face,
            HIGHLIGHT_CORNER_RADIUS,
            Stroke::new(
                GEAR_PRESS_OUTLINE.width,
                GEAR_PRESS_OUTLINE.color.gamma_multiply(press),
            ),
            StrokeKind::Inside,
        ));
    }
    ui.painter().extend(shapes);
    ui.painter().text(
        face.center() - Vec2::new(GEAR_X_OFFSET, 0.0),
        Align2::CENTER_CENTER,
        GEAR_GLYPH,
        FontId::proportional(GEAR_FONT_SIZE),
        ACCENT.lerp_to_gamma(ink_over(panel_fill, GEAR_ALPHA), GEAR_HOVER_LIFT * hover),
    );
    if focused {
        focus_ring(ui, rect, BUTTON_FOCUS_MARGIN);
    }
    response
}

/// A button's hover and press transitions, each from 0 to 1.
fn button_transitions(ui: &egui::Ui, response: &egui::Response) -> (f32, f32) {
    let held = response.is_pointer_button_down_on();
    let press_seconds = if held { PRESS_SECONDS } else { RELEASE_SECONDS };
    let press = ui
        .ctx()
        .animate_bool_with_time(response.id.with("press"), held, press_seconds);
    (
        transition(ui, response.id, "hover", response.hovered()),
        press,
    )
}

/// Paints one selector as adjacent cells inside a glowing outline and reports
/// the index of the segment that was clicked. The lit fill slides to a newly
/// lit segment. Each segment is its own click widget, so Tab order and
/// Space/Enter reach every one of them.
pub(crate) fn segmented_selector(ui: &mut egui::Ui, id: Id, segments: &[Segment]) -> Option<usize> {
    // The container is allocated in one space, so it never wraps internally.
    let width: f32 = segments
        .iter()
        .map(|segment| pill_width(segment.label))
        .sum();
    let (_, container) = ui.allocate_space(Vec2::new(width, PILL_HEIGHT));
    let panel_fill = ui.visuals().panel_fill;
    let quiet_ink = ui.visuals().widgets.inactive.fg_stroke.color;
    let lit_ink = ink_over(panel_fill, LIT_ALPHA);

    let mut shapes = Vec::new();
    inner_glow(&mut shapes, container, TRACK_GLOW);
    let mut cells = Vec::with_capacity(segments.len());
    let mut lit_cell = None;
    let mut picked = None;
    let mut left = container.left();
    for (index, segment) in segments.iter().enumerate() {
        let cell = Rect::from_min_size(
            egui::pos2(left, container.top()),
            Vec2::new(pill_width(segment.label), PILL_HEIGHT),
        );
        left = cell.right();
        let response = ui.interact(cell, id.with(segment.label), Sense::click());
        if response.clicked() {
            picked = Some(index);
        }
        if segment.lit {
            lit_cell = Some(cell);
        }
        let hovered = response.hovered() && !segment.lit;
        let hover = transition(ui, response.id, "hover", hovered);
        if hover > 0.0 {
            let press_alpha = if response.is_pointer_button_down_on() {
                SEGMENT_PRESS_ALPHA
            } else {
                0.0
            };
            let alpha = (SEGMENT_HOVER_ALPHA + press_alpha) * hover;
            fill(&mut shapes, cell, alpha, 0.0);
            inner_glow(&mut shapes, cell, LIT_GLOW * HOVER_LEVEL * hover);
        }
        let lit = transition(ui, response.id, "lit", segment.lit);
        let ink = quiet_ink.lerp_to_gamma(lit_ink, lit);
        cells.push((cell, segment.label, ink, response.has_focus()));
    }
    if let Some(cell) = lit_cell {
        let sliding = sliding_cell(ui, id, container, cell);
        halo(&mut shapes, sliding, panel_fill, 1.0);
        fill(&mut shapes, sliding, LIT_ALPHA, 1.0);
        inner_glow(&mut shapes, sliding, LIT_GLOW);
    }
    ui.painter().extend(shapes);
    // Labels and focus rings go last, so no neighbour's fill covers them.
    for (cell, label, ink, focused) in cells {
        ui.painter().text(
            cell.center(),
            Align2::CENTER_CENTER,
            label,
            FontId::proportional(PILL_FONT_SIZE),
            ink,
        );
        if focused {
            focus_ring(ui, cell, PILL_FOCUS_MARGIN);
        }
    }
    picked
}

/// Where the lit fill sits on its way to `cell`. The transition runs on the
/// offset inside `container`, so scrolling or resizing never animates it.
fn sliding_cell(ui: &egui::Ui, id: Id, container: Rect, cell: Rect) -> Rect {
    let animate = |part: &str, value: f32| {
        ui.ctx()
            .animate_value_with_time(id.with(part), value, HOVER_SECONDS)
    };
    let offset = animate("lit_offset", cell.left() - container.left());
    let width = animate("lit_width", cell.width());
    Rect::from_min_size(
        container.min + Vec2::new(offset, 0.0),
        Vec2::new(width, cell.height()),
    )
}

/// The backdrop of an input field, to paint beneath its text. A focused field
/// lights up fully and gains a crisp edge; a hovered one lights up in part.
pub(crate) fn field_backdrop(
    ui: &egui::Ui,
    id: Id,
    rect: Rect,
    hovered: bool,
    focused: bool,
) -> Shape {
    let hover = transition(ui, id, "field_hover", hovered);
    let focus = transition(ui, id, "field_focus", focused);
    let active = hover.max(focus);
    let level = lerp(HOVER_LEVEL, 1.0, focus);

    let mut shapes = Vec::new();
    if active > 0.0 {
        let panel_fill = ui.visuals().panel_fill;
        halo(&mut shapes, rect, panel_fill, active * level);
    }
    inner_glow(&mut shapes, rect, TRACK_GLOW);
    if active > 0.0 {
        fill(
            &mut shapes,
            slide_from_left(rect, active),
            FIELD_ALPHA * level,
            FIELD_SHEEN * active * level,
        );
        inner_glow(&mut shapes, rect, LIT_GLOW * active * level);
    }
    if focus > 0.0 {
        shapes.push(Shape::rect_stroke(
            rect,
            HIGHLIGHT_CORNER_RADIUS,
            Stroke::new(1.0, tone(ACCENT, FIELD_FOCUS_EDGE_ALPHA * focus)),
            StrokeKind::Inside,
        ));
    }
    Shape::Vec(shapes)
}

fn transition(ui: &egui::Ui, id: Id, part: &str, on: bool) -> f32 {
    ui.ctx()
        .animate_bool_with_time(id.with(part), on, HOVER_SECONDS)
}

/// The outer glow around `rect`. Its interior is cleared to `under`, so the
/// glow stays outside.
fn halo(shapes: &mut Vec<Shape>, rect: Rect, under: Color32, strength: f32) {
    shapes.push(
        RectShape::filled(
            rect,
            HIGHLIGHT_CORNER_RADIUS,
            tone(ACCENT, HALO_ALPHA * strength),
        )
        .with_blur_width(HALO_BLUR)
        .into(),
    );
    shapes.push(Shape::rect_filled(rect, HIGHLIGHT_CORNER_RADIUS, under));
}

/// The accent fill at `alpha`, with a light along its top at `sheen` strength
/// that fades out at the middle.
fn fill(shapes: &mut Vec<Shape>, rect: Rect, alpha: f32, sheen: f32) {
    let inner = rect.shrink(1.0);
    if !inner.is_positive() {
        return;
    }
    shapes.push(Shape::rect_filled(
        rect,
        HIGHLIGHT_CORNER_RADIUS,
        tone(ACCENT, alpha),
    ));
    if sheen <= 0.0 {
        return;
    }
    let light = tone(
        ACCENT.lerp_to_gamma(Color32::WHITE, SHEEN_LIFT),
        SHEEN_ALPHA * sheen,
    );
    let mut mesh = Mesh::default();
    for (y, color) in [
        (inner.top(), light),
        (inner.center().y, Color32::TRANSPARENT),
    ] {
        mesh.colored_vertex(egui::pos2(inner.left(), y), color);
        mesh.colored_vertex(egui::pos2(inner.right(), y), color);
    }
    mesh.add_triangle(0, 1, 2);
    mesh.add_triangle(1, 2, 3);
    shapes.push(Shape::mesh(mesh));
}

fn inner_glow(shapes: &mut Vec<Shape>, rect: Rect, strength: f32) {
    for glow in HIGHLIGHT_AURA_GLOWS {
        shapes.push(Shape::rect_stroke(
            rect,
            HIGHLIGHT_CORNER_RADIUS,
            Stroke::new(glow.width, tone(ACCENT, f32::from(glow.alpha) * strength)),
            StrokeKind::Inside,
        ));
    }
}

fn focus_ring(ui: &egui::Ui, rect: Rect, margin: f32) {
    ui.painter().rect_stroke(
        rect.expand(margin),
        HIGHLIGHT_CORNER_RADIUS + margin,
        Stroke::new(FOCUS_RING_WIDTH, ACCENT),
        StrokeKind::Middle,
    );
}

/// The part of `rect` a fill sliding in from the left covers at `progress`.
fn slide_from_left(rect: Rect, progress: f32) -> Rect {
    rect.with_max_x(lerp(rect.left(), rect.right(), progress))
}

/// White or black, whichever contrasts more with the accent at `alpha` over
/// `under`.
fn ink_over(under: Color32, alpha: f32) -> Color32 {
    // The relative luminance at which white and black contrast equally.
    const EQUAL_CONTRAST_LUMINANCE: f32 = 0.179;
    let fill = Rgba::from(under.lerp_to_gamma(ACCENT, alpha / 255.0));
    let luminance = 0.2126 * fill.r() + 0.7152 * fill.g() + 0.0722 * fill.b();
    if luminance > EQUAL_CONTRAST_LUMINANCE {
        Color32::BLACK
    } else {
        Color32::WHITE
    }
}

/// `color` at a fractional `alpha`, out of 255.
fn tone(color: Color32, alpha: f32) -> Color32 {
    tone_at(color, alpha.round().clamp(0.0, 255.0) as u8)
}

fn lerp(from: f32, to: f32, progress: f32) -> f32 {
    egui::lerp(from..=to, progress)
}

#[cfg(test)]
mod tests {
    use eframe::egui::{Color32, Visuals};

    use super::{LIT_ALPHA, ink_over};

    #[test]
    fn a_strong_accent_fill_takes_white_ink_in_both_themes() {
        for visuals in [Visuals::dark(), Visuals::light()] {
            assert_eq!(ink_over(visuals.panel_fill, 255.0), Color32::WHITE);
        }
        assert_eq!(
            ink_over(Visuals::dark().panel_fill, LIT_ALPHA),
            Color32::WHITE
        );
    }

    #[test]
    fn a_faint_accent_fill_takes_the_ink_that_contrasts_with_the_panel() {
        assert_eq!(ink_over(Visuals::dark().panel_fill, 20.0), Color32::WHITE);
        assert_eq!(ink_over(Visuals::light().panel_fill, 20.0), Color32::BLACK);
    }
}
