//! Embedded splash logo rasterization and splash-only texture cache.

use eframe::egui;

const LOGO_SVG: &[u8] = include_bytes!("../assets/splash-logo.svg");
pub(crate) const LOGICAL_WIDTH: f64 = 350.0;
pub(crate) const LOGICAL_HEIGHT: f64 = 184.0;

pub(crate) fn load_logo_image(width: u32, height: u32) -> Result<egui::ColorImage, String> {
    load_logo_image_from_svg(LOGO_SVG, width, height)
}

fn load_logo_image_from_svg(
    svg: &[u8],
    width: u32,
    height: u32,
) -> Result<egui::ColorImage, String> {
    egui_extras::image::load_svg_bytes_with_size(
        svg,
        egui::SizeHint::Size {
            width,
            height,
            maintain_aspect_ratio: false,
        },
        &Default::default(),
    )
}

pub(crate) fn physical_size(scale_factor: f64) -> [u32; 2] {
    [
        (LOGICAL_WIDTH * scale_factor).round() as u32,
        (LOGICAL_HEIGHT * scale_factor).round() as u32,
    ]
}

pub(crate) struct SplashLogo {
    texture: egui::TextureHandle,
}

impl SplashLogo {
    pub(crate) fn load(ctx: &egui::Context, scale_factor: f64) -> Result<Self, String> {
        Self::load_with(ctx, scale_factor, load_logo_image)
    }

    #[cfg(test)]
    pub(crate) fn load_from_svg(
        ctx: &egui::Context,
        svg: &[u8],
        scale_factor: f64,
    ) -> Result<Self, String> {
        Self::load_with(ctx, scale_factor, |width, height| {
            load_logo_image_from_svg(svg, width, height)
        })
    }

    fn load_with(
        ctx: &egui::Context,
        scale_factor: f64,
        load: impl FnOnce(u32, u32) -> Result<egui::ColorImage, String>,
    ) -> Result<Self, String> {
        let [width, height] = physical_size(scale_factor);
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

    use super::{SplashLogo, load_logo_image, physical_size};

    fn pixel_at(image: &egui::ColorImage, x: usize, y: usize) -> egui::Color32 {
        image.pixels[y * image.size[0] + x]
    }

    fn assert_transparent(image: &egui::ColorImage, x: usize, y: usize) {
        assert_eq!(
            pixel_at(image, x, y).a(),
            0,
            "expected transparent pixel at ({x}, {y})"
        );
    }

    const GRADIENT_STOPS: [(f32, [f32; 3]); 3] = [
        (0.0, [120.0, 80.0, 239.0]),
        (0.55, [106.0, 76.0, 227.0]),
        (1.0, [87.0, 72.0, 210.0]),
    ];

    fn expected_gradient_at(x: f32, y: f32) -> [f32; 3] {
        let length_squared = 350.0 * 350.0 + 184.0 * 184.0;
        let t = ((x * 350.0 + y * 184.0) / length_squared).clamp(0.0, 1.0);
        for stops in GRADIENT_STOPS.windows(2) {
            let (start_t, start) = stops[0];
            let (end_t, end) = stops[1];
            if t > end_t {
                continue;
            }
            let progress = (t - start_t) / (end_t - start_t);
            return [
                start[0] + (end[0] - start[0]) * progress,
                start[1] + (end[1] - start[1]) * progress,
                start[2] + (end[2] - start[2]) * progress,
            ];
        }
        GRADIENT_STOPS[GRADIENT_STOPS.len() - 1].1
    }

    #[test]
    fn embedded_logo_asset_loads() {
        let image = load_logo_image(350, 184).expect("embedded logo should load");

        assert_eq!(image.size, [350, 184]);
    }

    #[test]
    fn physical_size_rounds_for_monitor_scale_factors() {
        assert_eq!(physical_size(1.0), [350, 184]);
        assert_eq!(physical_size(1.25), [438, 230]);
        assert_eq!(physical_size(1.5), [525, 276]);
        assert_eq!(physical_size(2.0), [700, 368]);
    }

    #[test]
    fn rasterized_logo_dimensions_match_requested_physical_size() {
        let [width, height] = physical_size(1.0);
        let image = load_logo_image(width, height).expect("logo should load at 1.0");
        assert_eq!(image.size, [350, 184]);

        let [width, height] = physical_size(2.0);
        let image = load_logo_image(width, height).expect("logo should load at 2.0");
        assert_eq!(image.size, [700, 368]);
    }

    #[test]
    fn logo_alpha_is_zero_at_corners_and_background() {
        let image = load_logo_image(350, 184).expect("logo should load");
        let background = [
            (0, 0),
            (349, 0),
            (0, 183),
            (349, 183),
            (20, 40),
            (40, 160),
            (340, 170),
        ];

        for (x, y) in background {
            assert_transparent(&image, x, y);
        }
    }

    #[test]
    fn logo_alpha_is_zero_at_sampled_cutout_cells_for_every_letter() {
        let image = load_logo_image(350, 184).expect("logo should load");
        let cutouts = [
            ("R", 131, 68),
            ("a", 172, 83),
            ("first p", 202, 83),
            ("second p", 239, 83),
            ("e", 284, 83),
            ("l stroke", 318, 68),
        ];
        for (letter, x, y) in cutouts {
            assert_eq!(
                pixel_at(&image, x, y).a(),
                0,
                "expected transparent {letter} cutout at ({x}, {y})"
            );
        }
    }

    #[test]
    fn logo_letter_spacing_cells_remain_arrow_interior() {
        let image = load_logo_image(350, 184).expect("logo should load");
        let gaps = [(153, 98), (191, 98), (228, 98), (266, 98), (303, 98)];
        for (x, y) in gaps {
            assert_eq!(
                pixel_at(&image, x, y).a(),
                255,
                "expected arrow interior at ({x}, {y})"
            );
        }
    }

    #[test]
    fn logo_arrow_interior_is_opaque_and_matches_gradient_stops() {
        let image = load_logo_image(350, 184).expect("logo should load");
        let samples = [(10usize, 92usize), (214, 60), (325, 125)];
        let tolerance = 3.0;

        for (x, y) in samples {
            let pixel = pixel_at(&image, x, y);
            assert_eq!(pixel.a(), 255, "expected opaque pixel at ({x}, {y})");
            let expected = expected_gradient_at(x as f32 + 0.5, y as f32 + 0.5);
            let actual = [pixel.r() as f32, pixel.g() as f32, pixel.b() as f32];
            for channel in 0..3 {
                assert!(
                    (actual[channel] - expected[channel]).abs() <= tolerance,
                    "channel {channel} at ({x}, {y}): actual {actual:?}, expected {expected:?}"
                );
            }
        }
    }

    #[test]
    fn logo_p_descenders_open_through_bottom_shaft_edge() {
        let image = load_logo_image(350, 184).expect("logo should load");

        assert_transparent(&image, 190, 131);
        assert_transparent(&image, 228, 131);
    }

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
