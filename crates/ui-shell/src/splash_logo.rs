//! Splash-only Logo texture cache and painting.

use eframe::egui;

use crate::logo::{self, Logo};

pub(crate) struct SplashLogo {
    texture: egui::TextureHandle,
}

impl SplashLogo {
    pub(crate) fn load(ctx: &egui::Context, scale_factor: f64) -> Result<Self, String> {
        Self::load_with(ctx, scale_factor, |width, height| {
            logo::load_image(width, height).map_err(|error| error.to_string())
        })
    }

    #[cfg(test)]
    pub(crate) fn load_from_svg(
        ctx: &egui::Context,
        svg: &[u8],
        scale_factor: f64,
    ) -> Result<Self, String> {
        Self::load_with(ctx, scale_factor, |width, height| {
            logo::load_image_from_svg(svg, width, height).map_err(|error| error.to_string())
        })
    }

    fn load_with(
        ctx: &egui::Context,
        scale_factor: f64,
        load: impl FnOnce(u32, u32) -> Result<egui::ColorImage, String>,
    ) -> Result<Self, String> {
        let [width, height] = logo::physical_size(Logo::logical_size(), scale_factor);
        let image = load(width, height)?;
        let texture = ctx.load_texture("rappel-splash-logo", image, egui::TextureOptions::LINEAR);
        Ok(Self { texture })
    }

    #[cfg(test)]
    pub(crate) fn texture(&self) -> &egui::TextureHandle {
        &self.texture
    }

    pub(crate) fn paint(&self, painter: &egui::Painter, rect: egui::Rect, opacity: f32) {
        let alpha = (opacity.clamp(0.0, 1.0) * 255.0).round() as u8;
        let uv = egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0));
        painter.image(
            self.texture.id(),
            rect,
            uv,
            egui::Color32::from_white_alpha(alpha),
        );
    }
}

#[cfg(test)]
mod tests {
    use eframe::egui;

    use super::SplashLogo;

    #[test]
    fn splash_logo_texture_is_created_at_physical_size() {
        let ctx = egui::Context::default();
        let logo = SplashLogo::load(&ctx, 2.0).expect("texture should load");

        assert_eq!(logo.texture().size(), [700, 368]);
    }

    #[test]
    fn splash_logo_paints_with_uniform_opacity_tint_at_the_requested_rect() {
        let ctx = egui::Context::default();
        let logo = SplashLogo::load(&ctx, 1.0).expect("texture should load");
        let rect = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(350.0, 184.0));
        let output = ctx.run_ui(egui::RawInput::default(), |ui| {
            logo.paint(ui.painter(), rect, 0.5);
        });
        let tint = egui::Color32::from_white_alpha(128);
        let (uniform_tint, painted_rect) = {
            let mesh = output
                .shapes
                .iter()
                .find_map(|clipped| match &clipped.shape {
                    egui::Shape::Mesh(mesh) if mesh.texture_id == logo.texture().id() => Some(mesh),
                    _ => None,
                })
                .expect("logo mesh should be painted");
            let positions = mesh
                .vertices
                .iter()
                .map(|vertex| vertex.pos)
                .collect::<Vec<_>>();
            (
                mesh.vertices.iter().all(|vertex| vertex.color == tint),
                egui::Rect::from_points(&positions),
            )
        };
        output.drop_without_applying_deltas();

        assert!(uniform_tint);
        assert_eq!(painted_rect, rect);
    }
}
