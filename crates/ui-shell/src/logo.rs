//! Canonical embedded Logo asset, rasterization and fitted canvas rendering.

use std::fmt;

use eframe::egui;

const LOGO_SVG: &[u8] = include_bytes!("../assets/logo.svg");
pub(crate) const LOGICAL_WIDTH: f64 = 350.0;
pub(crate) const LOGICAL_HEIGHT: f64 = 184.0;

/// Failure to load or rasterize the Logo.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum LogoError {
    /// A fitted canvas requested a zero width or height.
    InvalidCanvasDimensions { width: u32, height: u32 },
    /// The SVG loader could not produce an image.
    LoadFailed(String),
}

impl fmt::Display for LogoError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidCanvasDimensions { width, height } => write!(
                f,
                "cannot fit Logo into a {width}x{height} canvas: width and height must be non-zero"
            ),
            Self::LoadFailed(message) => f.write_str(message),
        }
    }
}

impl std::error::Error for LogoError {}

pub(crate) fn load_image(width: u32, height: u32) -> Result<egui::ColorImage, LogoError> {
    load_image_from_svg(LOGO_SVG, width, height)
}

pub(crate) fn load_image_from_svg(
    svg: &[u8],
    width: u32,
    height: u32,
) -> Result<egui::ColorImage, LogoError> {
    egui_extras::image::load_svg_bytes_with_size(
        svg,
        egui::SizeHint::Size {
            width,
            height,
            maintain_aspect_ratio: false,
        },
        &Default::default(),
    )
    .map_err(LogoError::LoadFailed)
}

pub(crate) fn physical_size(scale_factor: f64) -> [u32; 2] {
    [
        (LOGICAL_WIDTH * scale_factor).round() as u32,
        (LOGICAL_HEIGHT * scale_factor).round() as u32,
    ]
}

/// The canonical Logo asset, its logical size and fitted-canvas rasterization.
pub struct Logo {
    svg: &'static [u8],
}

impl Logo {
    const fn new() -> Self {
        Self { svg: LOGO_SVG }
    }

    /// The canonical logical width and height of the Logo.
    pub const fn logical_size() -> [f32; 2] {
        [LOGICAL_WIDTH as f32, LOGICAL_HEIGHT as f32]
    }

    /// Rasterizes the Logo fitted inside the requested canvas and centers it,
    /// leaving unused canvas pixels fully transparent.
    pub fn rasterize_fitted(
        canvas_width: u32,
        canvas_height: u32,
    ) -> Result<FittedLogo, LogoError> {
        Self::new().rasterize_fitted_canvas(canvas_width, canvas_height)
    }

    fn rasterize_fitted_canvas(
        &self,
        canvas_width: u32,
        canvas_height: u32,
    ) -> Result<FittedLogo, LogoError> {
        let [fitted_width, fitted_height] = fitted_dimensions(canvas_width, canvas_height)?;
        let image = load_image_from_svg(self.svg, fitted_width, fitted_height)?;
        let offset_x = (canvas_width - fitted_width) / 2;
        let offset_y = (canvas_height - fitted_height) / 2;
        let canvas_width_usize = canvas_width as usize;
        let mut rgba = vec![0u8; canvas_width_usize * canvas_height as usize * 4];

        for y in 0..fitted_height {
            for x in 0..fitted_width {
                let pixel = image.pixels[(y * image.size[0] as u32 + x) as usize];
                if pixel.a() == 0 {
                    continue;
                }
                let index =
                    ((y + offset_y) as usize * canvas_width_usize + (x + offset_x) as usize) * 4;
                rgba[index..index + 4].copy_from_slice(&pixel.to_srgba_unmultiplied());
            }
        }

        Ok(FittedLogo {
            width: canvas_width,
            height: canvas_height,
            rgba,
        })
    }
}

/// The Logo rendered at its aspect-preserving fit and centered on a
/// transparent canvas.
pub struct FittedLogo {
    /// Output canvas width in pixels.
    pub width: u32,
    /// Output canvas height in pixels.
    pub height: u32,
    /// Row-major straight-alpha sRGBA bytes, `width * height * 4` long.
    pub rgba: Vec<u8>,
}

fn fitted_dimensions(canvas_width: u32, canvas_height: u32) -> Result<[u32; 2], LogoError> {
    if canvas_width == 0 || canvas_height == 0 {
        return Err(LogoError::InvalidCanvasDimensions {
            width: canvas_width,
            height: canvas_height,
        });
    }
    let scale = (canvas_width as f64 / LOGICAL_WIDTH).min(canvas_height as f64 / LOGICAL_HEIGHT);
    Ok([
        (LOGICAL_WIDTH * scale).round() as u32,
        (LOGICAL_HEIGHT * scale).round() as u32,
    ])
}

#[cfg(test)]
mod tests {
    use eframe::egui;

    use super::{
        FittedLogo, LOGICAL_HEIGHT, LOGICAL_WIDTH, Logo, LogoError, load_image,
        load_image_from_svg, physical_size,
    };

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

    fn fitted_pixel_at(logo: &FittedLogo, x: u32, y: u32) -> [u8; 4] {
        let index = ((y * logo.width + x) * 4) as usize;
        logo.rgba[index..index + 4].try_into().unwrap()
    }

    const CUTOUTS: [(&str, usize, usize); 6] = [
        ("R", 131, 68),
        ("a", 172, 83),
        ("first p", 202, 83),
        ("second p", 239, 83),
        ("e", 284, 83),
        ("l stroke", 318, 68),
    ];

    const GRADIENT_STOPS: [(f32, [f32; 3]); 3] = [
        (0.0, [120.0, 80.0, 239.0]),
        (0.55, [106.0, 76.0, 227.0]),
        (1.0, [87.0, 72.0, 210.0]),
    ];

    fn expected_gradient_at(x: f32, y: f32) -> [f32; 3] {
        let width = LOGICAL_WIDTH as f32;
        let height = LOGICAL_HEIGHT as f32;
        let length_squared = width * width + height * height;
        let t = ((x * width + y * height) / length_squared).clamp(0.0, 1.0);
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

    fn assert_rgb_near(actual: [u8; 3], expected: [f32; 3], tolerance: f32, context: &str) {
        for channel in 0..3 {
            assert!(
                (actual[channel] as f32 - expected[channel]).abs() <= tolerance,
                "{context}: channel {channel}: actual {actual:?}, expected {expected:?}"
            );
        }
    }

    #[test]
    fn embedded_logo_asset_loads() {
        let image = load_image(350, 184).expect("embedded logo should load");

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
        let image = load_image(width, height).expect("logo should load at 1.0");
        assert_eq!(image.size, [350, 184]);

        let [width, height] = physical_size(2.0);
        let image = load_image(width, height).expect("logo should load at 2.0");
        assert_eq!(image.size, [700, 368]);
    }

    #[test]
    fn logo_alpha_is_zero_at_corners_and_background() {
        let image = load_image(350, 184).expect("logo should load");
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
        let image = load_image(350, 184).expect("logo should load");
        for (letter, x, y) in CUTOUTS {
            assert_eq!(
                pixel_at(&image, x, y).a(),
                0,
                "expected transparent {letter} cutout at ({x}, {y})"
            );
        }
    }

    #[test]
    fn logo_letter_spacing_cells_remain_arrow_interior() {
        let image = load_image(350, 184).expect("logo should load");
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
        let image = load_image(350, 184).expect("logo should load");
        let samples = [(10usize, 92usize), (214, 60), (325, 125)];
        let tolerance = 3.0;

        for (x, y) in samples {
            let pixel = pixel_at(&image, x, y);
            assert_eq!(pixel.a(), 255, "expected opaque pixel at ({x}, {y})");
            let expected = expected_gradient_at(x as f32 + 0.5, y as f32 + 0.5);
            assert_rgb_near(
                [pixel.r(), pixel.g(), pixel.b()],
                expected,
                tolerance,
                &format!("({x}, {y})"),
            );
        }
    }

    #[test]
    fn logo_p_descenders_open_through_bottom_shaft_edge() {
        let image = load_image(350, 184).expect("logo should load");

        assert_transparent(&image, 190, 131);
        assert_transparent(&image, 228, 131);
    }

    #[test]
    fn fitted_32x32_canvas_has_transparent_padding_and_centered_artwork_bounds() {
        let logo = Logo::rasterize_fitted(32, 32).expect("fitted logo should rasterize");

        assert_eq!((logo.width, logo.height), (32, 32));
        assert_eq!(logo.rgba.len(), 32 * 32 * 4);

        for (x, y) in [(0, 0), (31, 0), (0, 31), (31, 31), (16, 3), (16, 28)] {
            assert_eq!(
                fitted_pixel_at(&logo, x, y),
                [0, 0, 0, 0],
                "expected transparent padding at ({x}, {y})"
            );
        }
        for y in 0..7 {
            for x in 0..32 {
                assert_eq!(
                    fitted_pixel_at(&logo, x, y)[3],
                    0,
                    "expected transparent top padding at ({x}, {y})"
                );
            }
        }
        for y in 24..32 {
            for x in 0..32 {
                assert_eq!(
                    fitted_pixel_at(&logo, x, y)[3],
                    0,
                    "expected transparent bottom padding at ({x}, {y})"
                );
            }
        }

        assert_eq!(alpha_bounds(&logo), (0, 7, 31, 23));
    }

    fn alpha_bounds(logo: &FittedLogo) -> (u32, u32, u32, u32) {
        let mut bounds = (u32::MAX, u32::MAX, 0, 0);
        for y in 0..logo.height {
            for x in 0..logo.width {
                if fitted_pixel_at(logo, x, y)[3] > 0 {
                    bounds.0 = bounds.0.min(x);
                    bounds.1 = bounds.1.min(y);
                    bounds.2 = bounds.2.max(x);
                    bounds.3 = bounds.3.max(y);
                }
            }
        }
        bounds
    }

    #[test]
    fn fitted_logo_preserves_aspect_and_centers_on_a_wide_canvas() {
        let logo = Logo::rasterize_fitted(100, 40).expect("fitted logo should rasterize");

        assert_eq!((logo.width, logo.height), (100, 40));
        assert_eq!(logo.rgba.len(), 100 * 40 * 4);
        assert_eq!(alpha_bounds(&logo), (12, 0, 87, 39));

        for x in [0, 11, 88, 99] {
            for y in 0..40 {
                assert_eq!(fitted_pixel_at(&logo, x, y), [0, 0, 0, 0]);
            }
        }
    }

    #[test]
    fn fitted_500x500_logo_preserves_cutouts_and_gradient_colours() {
        let logo = Logo::rasterize_fitted(500, 500).expect("fitted logo should rasterize");

        assert_eq!((logo.width, logo.height), (500, 500));
        assert_eq!(alpha_bounds(&logo), (0, 118, 499, 380));

        let offset_y = 118u32;
        let scale_x = 500.0 / LOGICAL_WIDTH as f32;
        let scale_y = 263.0 / LOGICAL_HEIGHT as f32;
        let mapped = |sx: usize, sy: usize| -> (u32, u32) {
            (
                ((sx as f32 + 0.5) * scale_x).floor() as u32,
                offset_y + ((sy as f32 + 0.5) * scale_y).floor() as u32,
            )
        };
        for (letter, sx, sy) in CUTOUTS {
            let (x, y) = mapped(sx, sy);
            assert_eq!(
                fitted_pixel_at(&logo, x, y)[3],
                0,
                "expected transparent {letter} cutout at ({x}, {y})"
            );
        }

        let samples = [(10usize, 92usize), (214, 60), (325, 125)];
        let tolerance = 3.0;
        for (sx, sy) in samples {
            let (x, y) = mapped(sx, sy);
            let pixel = fitted_pixel_at(&logo, x, y);
            assert_eq!(pixel[3], 255, "expected opaque pixel at ({x}, {y})");
            let source_x = (x as f32 + 0.5) / scale_x;
            let source_y = ((y - offset_y) as f32 + 0.5) / scale_y;
            let expected = expected_gradient_at(source_x, source_y);
            assert_rgb_near(
                [pixel[0], pixel[1], pixel[2]],
                expected,
                tolerance,
                &format!("({x}, {y})"),
            );
        }
    }

    #[test]
    fn fitted_logo_output_is_straight_alpha() {
        let logo = Logo::rasterize_fitted(500, 500).expect("fitted logo should rasterize");
        assert_eq!((logo.width, logo.height), (500, 500));
        let offset_y = 118u32;
        let scale_x = 500.0 / LOGICAL_WIDTH as f32;
        let scale_y = 263.0 / LOGICAL_HEIGHT as f32;

        let mut partial = None;
        for y in 0..logo.height {
            for x in 0..logo.width {
                let pixel = fitted_pixel_at(&logo, x, y);
                if (80..=180).contains(&pixel[3]) {
                    partial = Some((x, y, pixel));
                    break;
                }
            }
            if partial.is_some() {
                break;
            }
        }
        let (x, y, pixel) = partial.expect("expected an antialiased partial-alpha edge pixel");
        let alpha = pixel[3];
        assert!((1..255).contains(&alpha));
        let source_x = (x as f32 + 0.5) / scale_x;
        let source_y = ((y - offset_y) as f32 + 0.5) / scale_y;
        let expected = expected_gradient_at(source_x, source_y);
        assert_rgb_near(
            [pixel[0], pixel[1], pixel[2]],
            expected,
            6.0,
            &format!("({x}, {y}) with alpha {alpha}"),
        );
        for channel in 0..3 {
            let premultiplied = expected[channel] * alpha as f32 / 255.0;
            let actual = f32::from(pixel[channel]);
            assert!(
                (actual - premultiplied).abs() >= 20.0,
                "channel {channel} at ({x}, {y}) with alpha {alpha} looks premultiplied: actual {actual}, premultiplied {premultiplied}"
            );
        }

        for y in 0..logo.height {
            for x in 0..logo.width {
                let pixel = fitted_pixel_at(&logo, x, y);
                if pixel[3] == 0 {
                    assert_eq!(pixel, [0, 0, 0, 0], "transparent pixel at ({x}, {y})");
                }
            }
        }
    }

    #[test]
    fn fitted_logo_rejects_zero_canvas_dimensions() {
        for (width, height) in [(0, 32), (32, 0), (0, 0)] {
            let error = Logo::rasterize_fitted(width, height)
                .err()
                .expect("a zero canvas dimension should be rejected");
            assert_eq!(error, LogoError::InvalidCanvasDimensions { width, height });
            assert_eq!(
                error.to_string(),
                format!(
                    "cannot fit Logo into a {width}x{height} canvas: width and height must be non-zero"
                )
            );
        }
    }

    #[test]
    fn loader_failure_displays_the_underlying_message() {
        let error = load_image_from_svg(b"<svg", 16, 16).expect_err("malformed svg should fail");
        let LogoError::LoadFailed(message) = error.clone() else {
            panic!("expected a loader failure, got {error:?}");
        };
        assert!(!message.is_empty(), "expected a human-readable error");
        assert_eq!(error.to_string(), message);
    }

    #[test]
    fn logo_error_is_a_cloneable_std_error() {
        fn assert_error<T: std::error::Error + Clone + 'static>() {}
        assert_error::<LogoError>();
    }

    #[test]
    fn logical_size_is_usable_in_a_const_expression() {
        const SIZE: [f32; 2] = Logo::logical_size();
        assert_eq!(SIZE, [350.0, 184.0]);
    }
}
