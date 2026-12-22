//! The glow shared by the highlighted history row and every lit control.

use eframe::egui::{Color32, Rect, Shape, Stroke, StrokeKind, epaint::RectShape};

/// The corner radius shared by the highlighted row, buttons, segmented
/// selectors and input fields.
pub(crate) const CORNER_RADIUS: f32 = 3.0;

/// One inner-glow layer of the Highlight aura.
#[derive(Clone, Copy)]
struct GlowLayer {
    /// The stroke width drawn inside the glowing rectangle.
    width: f32,
    /// The layer's tone alpha, out of 255.
    alpha: u8,
}

/// The inner glow's stacked inside strokes. Wider layers come first so
/// overlapping strokes build alpha nearest the border.
const INNER_GLOW: [GlowLayer; 4] = [
    GlowLayer {
        width: 4.75,
        alpha: 7,
    },
    GlowLayer {
        width: 3.4,
        alpha: 10,
    },
    GlowLayer {
        width: 2.25,
        alpha: 15,
    },
    GlowLayer {
        width: 1.6,
        alpha: 19,
    },
];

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
    INNER_GLOW.map(|layer| {
        Shape::rect_stroke(
            rect,
            CORNER_RADIUS,
            Stroke::new(
                layer.width,
                tone_at(tone, f32::from(layer.alpha) * strength),
            ),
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
