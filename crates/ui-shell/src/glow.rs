//! The glow shared by the highlighted history row and every lit control.

use eframe::egui::{Color32, Rect, Shape, Stroke, StrokeKind, epaint::RectShape};

/// The corner radius shared by the highlighted row, buttons, segmented
/// selectors and input fields.
pub(crate) const CORNER_RADIUS: f32 = 3.0;

/// The inner glow's stacked inside strokes, widest first so overlapping strokes
/// build alpha nearest the border, as `(width, alpha)`.
const INNER_GLOW: [(f32, u8); 4] = [(4.75, 7), (3.4, 10), (2.25, 15), (1.6, 19)];

/// The outer glow around `rect`. Its interior is cleared to `under`, so the
/// glow stays outside.
pub(crate) fn halo(rect: Rect, color: Color32, blur_width: f32, under: Color32) -> [Shape; 2] {
    [
        RectShape::filled(rect, CORNER_RADIUS, color)
            .with_blur_width(blur_width)
            .into(),
        Shape::rect_filled(rect, CORNER_RADIUS, under),
    ]
}

/// The glow along the inside of `rect`'s edge, with every layer's alpha scaled
/// by `strength`.
pub(crate) fn inner_glow(rect: Rect, tone: Color32, strength: f32) -> [Shape; 4] {
    INNER_GLOW.map(|(width, alpha)| {
        Shape::rect_stroke(
            rect,
            CORNER_RADIUS,
            Stroke::new(width, tone_at(tone, f32::from(alpha) * strength)),
            StrokeKind::Inside,
        )
    })
}

/// `tone` at a fractional `alpha`, out of 255, in egui's stored premultiplied
/// form.
pub(crate) fn tone_at(tone: Color32, alpha: f32) -> Color32 {
    let alpha = alpha.round().clamp(0.0, 255.0) as u8;
    Color32::from_rgba_unmultiplied(tone.r(), tone.g(), tone.b(), alpha)
}
