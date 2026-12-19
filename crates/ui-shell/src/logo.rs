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

pub(crate) fn physical_size(logical_size: [f32; 2], scale: f64) -> [u32; 2] {
    let width = (f64::from(logical_size[0]) * scale).round().max(1.0) as u32;
    let height = (f64::from(logical_size[1]) * scale).round().max(1.0) as u32;
    [width, height]
}

type LogoLoader = Box<dyn Fn(u32, u32) -> Result<egui::ColorImage, LogoError>>;

#[derive(Default)]
enum TextureState {
    #[default]
    NotLoaded,
    Ready {
        physical_size: [u32; 2],
        texture: egui::TextureHandle,
    },
    Failed(LogoError),
}

/// The canonical Logo asset, its logical size and fitted-canvas rasterization.
pub struct Logo {
    svg: &'static [u8],
    loader: LogoLoader,
    texture: TextureState,
}

impl Default for Logo {
    fn default() -> Self {
        Self::new()
    }
}

impl Logo {
    pub(crate) fn new() -> Self {
        Self {
            svg: LOGO_SVG,
            loader: Box::new(load_image),
            texture: TextureState::NotLoaded,
        }
    }

    #[cfg(test)]
    pub(crate) fn with_loader(
        loader: impl Fn(u32, u32) -> Result<egui::ColorImage, LogoError> + 'static,
    ) -> Self {
        Self {
            svg: LOGO_SVG,
            loader: Box::new(loader),
            texture: TextureState::NotLoaded,
        }
    }

    /// The canonical logical width and height of the Logo.
    pub const fn logical_size() -> [f32; 2] {
        [LOGICAL_WIDTH as f32, LOGICAL_HEIGHT as f32]
    }

    pub(crate) fn ensure_texture(
        &mut self,
        ctx: &egui::Context,
        logical_size: [f32; 2],
        scale: f64,
    ) -> Result<(), LogoError> {
        let physical_size = physical_size(logical_size, scale);
        match &self.texture {
            TextureState::Ready {
                physical_size: ready_size,
                ..
            } if *ready_size == physical_size => return Ok(()),
            TextureState::Failed(error) => return Err(error.clone()),
            TextureState::NotLoaded | TextureState::Ready { .. } => {}
        }
        match (self.loader)(physical_size[0], physical_size[1]) {
            Ok(image) => {
                let texture = ctx.load_texture("rappel-logo", image, egui::TextureOptions::LINEAR);
                self.texture = TextureState::Ready {
                    physical_size,
                    texture,
                };
                Ok(())
            }
            Err(error) => {
                tracing::error!("could not load the Logo: {error}");
                self.texture = TextureState::Failed(error.clone());
                Err(error)
            }
        }
    }

    pub(crate) fn paint(&self, painter: &egui::Painter, rect: egui::Rect, opacity: f32) {
        let TextureState::Ready { texture, .. } = &self.texture else {
            return;
        };
        let alpha = (opacity.clamp(0.0, 1.0) * 255.0).round() as u8;
        let uv = egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0));
        painter.image(
            texture.id(),
            rect,
            uv,
            egui::Color32::from_white_alpha(alpha),
        );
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
    use std::cell::RefCell;
    use std::rc::Rc;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::{Arc, Mutex};

    use eframe::egui;

    use super::{
        FittedLogo, LOGICAL_HEIGHT, LOGICAL_WIDTH, Logo, LogoError, load_image,
        load_image_from_svg, physical_size,
    };

    struct RecordingSubscriber {
        messages: Arc<Mutex<Vec<String>>>,
    }

    impl tracing::Subscriber for RecordingSubscriber {
        fn enabled(&self, _metadata: &tracing::Metadata<'_>) -> bool {
            true
        }

        fn new_span(&self, _span: &tracing::span::Attributes<'_>) -> tracing::span::Id {
            tracing::span::Id::from_u64(1)
        }

        fn record(&self, _span: &tracing::span::Id, _values: &tracing::span::Record<'_>) {}

        fn record_follows_from(&self, _span: &tracing::span::Id, _follows: &tracing::span::Id) {}

        fn event(&self, event: &tracing::Event<'_>) {
            struct MessageVisitor(String);
            impl tracing::field::Visit for MessageVisitor {
                fn record_debug(
                    &mut self,
                    field: &tracing::field::Field,
                    value: &dyn std::fmt::Debug,
                ) {
                    if field.name() == "message" {
                        self.0 = format!("{value:?}");
                    }
                }

                fn record_str(&mut self, field: &tracing::field::Field, value: &str) {
                    if field.name() == "message" {
                        self.0 = value.to_owned();
                    }
                }
            }
            let mut visitor = MessageVisitor(String::new());
            event.record(&mut visitor);
            self.messages.lock().unwrap().push(visitor.0);
        }

        fn enter(&self, _span: &tracing::span::Id) {}

        fn exit(&self, _span: &tracing::span::Id) {}
    }

    fn solid_image(width: u32, height: u32) -> Result<egui::ColorImage, LogoError> {
        Ok(egui::ColorImage::filled(
            [width as usize, height as usize],
            egui::Color32::WHITE,
        ))
    }

    struct PaintedLogo {
        texture_id: egui::TextureId,
        rect: egui::Rect,
        uv: egui::Rect,
        colours: Vec<egui::Color32>,
    }

    fn painted_logo(
        ctx: &egui::Context,
        logo: &Logo,
        rect: egui::Rect,
        opacity: f32,
    ) -> Option<PaintedLogo> {
        let output = ctx.run_ui(egui::RawInput::default(), |ui| {
            logo.paint(ui.painter(), rect, opacity);
        });
        let painted = output
            .shapes
            .iter()
            .find_map(|clipped| match &clipped.shape {
                egui::Shape::Mesh(mesh) => {
                    let positions: Vec<egui::Pos2> =
                        mesh.vertices.iter().map(|vertex| vertex.pos).collect();
                    let uvs: Vec<egui::Pos2> =
                        mesh.vertices.iter().map(|vertex| vertex.uv).collect();
                    Some(PaintedLogo {
                        texture_id: mesh.texture_id,
                        rect: egui::Rect::from_points(&positions),
                        uv: egui::Rect::from_points(&uvs),
                        colours: mesh.vertices.iter().map(|vertex| vertex.color).collect(),
                    })
                }
                _ => None,
            });
        output.drop_without_applying_deltas();
        painted
    }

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
        assert_eq!(physical_size(Logo::logical_size(), 1.0), [350, 184]);
        assert_eq!(physical_size(Logo::logical_size(), 1.25), [438, 230]);
        assert_eq!(physical_size(Logo::logical_size(), 1.5), [525, 276]);
        assert_eq!(physical_size(Logo::logical_size(), 2.0), [700, 368]);
    }

    #[test]
    fn ensure_texture_requests_rounded_physical_sizes_for_the_full_logo() {
        for (scale, expected) in [
            (1.0_f64, [350_u32, 184]),
            (1.25, [438, 230]),
            (1.5, [525, 276]),
            (2.0, [700, 368]),
        ] {
            let ctx = egui::Context::default();
            let requested = Rc::new(RefCell::new(Vec::new()));
            let mut logo = Logo::with_loader({
                let requested = Rc::clone(&requested);
                move |width, height| {
                    requested.borrow_mut().push([width, height]);
                    solid_image(width, height)
                }
            });
            logo.ensure_texture(&ctx, Logo::logical_size(), scale)
                .expect("texture should load");
            assert_eq!(
                *requested.borrow(),
                vec![expected],
                "unexpected physical size at scale {scale}"
            );
        }
    }

    #[test]
    fn ensure_texture_requests_rounded_physical_sizes_for_the_header_logo() {
        let [logical_width, logical_height] = Logo::logical_size();
        let paint_height = 56.0;
        let logical_size = [paint_height * logical_width / logical_height, paint_height];
        for (scale, expected) in [
            (1.0_f64, [107_u32, 56]),
            (1.5, [160, 84]),
            (2.0, [213, 112]),
        ] {
            let ctx = egui::Context::default();
            let requested = Rc::new(RefCell::new(Vec::new()));
            let mut logo = Logo::with_loader({
                let requested = Rc::clone(&requested);
                move |width, height| {
                    requested.borrow_mut().push([width, height]);
                    solid_image(width, height)
                }
            });
            logo.ensure_texture(&ctx, logical_size, scale)
                .expect("texture should load");
            assert_eq!(
                *requested.borrow(),
                vec![expected],
                "unexpected header physical size at scale {scale}"
            );
        }
    }

    #[test]
    fn ensure_texture_clamps_physical_size_to_at_least_one_pixel_per_axis() {
        for (logical_size, scale, expected) in [
            ([0.0_f32, 0.0], 1.0_f64, [1_u32, 1]),
            ([350.0, 184.0], 0.0, [1, 1]),
            ([10.0, 184.0], 0.1, [1, 18]),
            ([350.0, 4.0], 0.001, [1, 1]),
        ] {
            let ctx = egui::Context::default();
            let requested = Rc::new(RefCell::new(Vec::new()));
            let mut logo = Logo::with_loader({
                let requested = Rc::clone(&requested);
                move |width, height| {
                    requested.borrow_mut().push([width, height]);
                    solid_image(width, height)
                }
            });
            logo.ensure_texture(&ctx, logical_size, scale)
                .expect("texture should load");
            assert_eq!(
                *requested.borrow(),
                vec![expected],
                "unexpected clamped size for {logical_size:?} at scale {scale}"
            );
        }
    }

    #[test]
    fn cached_texture_is_reused_for_the_same_physical_size_and_rebuilt_for_a_changed_one() {
        let ctx = egui::Context::default();
        let requested = Rc::new(RefCell::new(Vec::new()));
        let mut logo = Logo::with_loader({
            let requested = Rc::clone(&requested);
            move |width, height| {
                requested.borrow_mut().push([width, height]);
                solid_image(width, height)
            }
        });
        let rect = egui::Rect::from_min_size(egui::Pos2::new(10.0, 20.0), egui::vec2(107.0, 56.0));

        logo.ensure_texture(&ctx, Logo::logical_size(), 1.0)
            .expect("texture should load at 1.0");
        let first = painted_logo(&ctx, &logo, rect, 1.0).expect("loaded logo should paint");
        assert_eq!(*requested.borrow(), vec![[350, 184]]);

        logo.ensure_texture(&ctx, [175.0, 92.0], 2.0)
            .expect("the same physical size should reuse the cached texture");
        let reused = painted_logo(&ctx, &logo, rect, 1.0).expect("cached logo should paint");
        assert_eq!(*requested.borrow(), vec![[350, 184]]);
        assert_eq!(reused.texture_id, first.texture_id);

        logo.ensure_texture(&ctx, Logo::logical_size(), 2.0)
            .expect("a changed physical size should rebuild the texture");
        let rebuilt = painted_logo(&ctx, &logo, rect, 1.0).expect("rebuilt logo should paint");
        assert_eq!(*requested.borrow(), vec![[350, 184], [700, 368]]);
        assert_ne!(rebuilt.texture_id, first.texture_id);
    }

    #[test]
    fn paint_does_nothing_before_a_texture_is_ready() {
        let ctx = egui::Context::default();
        let logo = Logo::default();
        let rect = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(350.0, 184.0));

        assert!(painted_logo(&ctx, &logo, rect, 1.0).is_none());
    }

    #[test]
    fn paint_covers_the_full_texture_rect_with_a_uniform_clamped_opacity_tint() {
        let ctx = egui::Context::default();
        let mut logo = Logo::with_loader(solid_image);
        logo.ensure_texture(&ctx, Logo::logical_size(), 1.0)
            .expect("texture should load");
        let rect = egui::Rect::from_min_size(egui::Pos2::new(12.0, 7.0), egui::vec2(107.0, 56.0));
        let full_uv = egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0));

        for (opacity, alpha) in [(0.5_f32, 128_u8), (1.0, 255), (1.5, 255), (-0.25, 0)] {
            let painted =
                painted_logo(&ctx, &logo, rect, opacity).expect("loaded logo should paint");
            assert_eq!(
                painted.uv, full_uv,
                "opacity {opacity} did not cover the full texture"
            );
            assert_eq!(
                painted.rect, rect,
                "opacity {opacity} moved the painted rect"
            );
            assert_eq!(painted.colours.len(), 4);
            let expected = egui::Color32::from_white_alpha(alpha);
            assert!(
                painted.colours.iter().all(|colour| *colour == expected),
                "opacity {opacity} did not paint a uniform tint {expected:?}: {:?}",
                painted.colours
            );
        }
    }

    #[test]
    fn failed_load_logs_once_is_not_retried_and_returns_the_cached_error() {
        let ctx = egui::Context::default();
        let calls = Arc::new(AtomicUsize::new(0));
        let mut logo = Logo::with_loader({
            let calls = Arc::clone(&calls);
            move |_, _| {
                calls.fetch_add(1, Ordering::SeqCst);
                Err(LogoError::LoadFailed("cannot rasterize".to_owned()))
            }
        });
        let messages = Arc::new(Mutex::new(Vec::new()));
        let subscriber = RecordingSubscriber {
            messages: Arc::clone(&messages),
        };
        tracing::subscriber::with_default(subscriber, || {
            for (logical_size, scale) in [
                (Logo::logical_size(), 1.0_f64),
                (Logo::logical_size(), 1.0),
                (Logo::logical_size(), 2.0),
                ([175.0_f32, 92.0], 2.0),
            ] {
                let error = logo
                    .ensure_texture(&ctx, logical_size, scale)
                    .expect_err("broken logo should fail");
                assert_eq!(error, LogoError::LoadFailed("cannot rasterize".to_owned()));
                assert_eq!(error.to_string(), "cannot rasterize");
            }
        });
        assert_eq!(calls.load(Ordering::SeqCst), 1, "failure should not retry");
        let messages = messages.lock().unwrap();
        assert_eq!(messages.len(), 1, "failure should log once");
        assert_eq!(messages[0], "could not load the Logo: cannot rasterize");
    }

    #[test]
    fn failed_reload_replaces_a_ready_texture_with_the_cached_failure() {
        let ctx = egui::Context::default();
        let calls = Arc::new(AtomicUsize::new(0));
        let mut logo = Logo::with_loader({
            let calls = Arc::clone(&calls);
            move |width, height| {
                if calls.fetch_add(1, Ordering::SeqCst) == 0 {
                    solid_image(width, height)
                } else {
                    Err(LogoError::LoadFailed("late failure".to_owned()))
                }
            }
        });
        let messages = Arc::new(Mutex::new(Vec::new()));
        let subscriber = RecordingSubscriber {
            messages: Arc::clone(&messages),
        };
        let rect = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(350.0, 184.0));
        tracing::subscriber::with_default(subscriber, || {
            logo.ensure_texture(&ctx, Logo::logical_size(), 1.0)
                .expect("first load should succeed");
            assert!(painted_logo(&ctx, &logo, rect, 1.0).is_some());

            let error = logo
                .ensure_texture(&ctx, Logo::logical_size(), 2.0)
                .expect_err("reload should fail");
            assert_eq!(error, LogoError::LoadFailed("late failure".to_owned()));
            assert!(painted_logo(&ctx, &logo, rect, 1.0).is_none());

            let cached = logo
                .ensure_texture(&ctx, Logo::logical_size(), 2.0)
                .expect_err("failed reload stays failed");
            assert_eq!(cached, error);
            let cached_at_previous_size = logo
                .ensure_texture(&ctx, Logo::logical_size(), 1.0)
                .expect_err("failed reload stays failed at any physical size");
            assert_eq!(cached_at_previous_size, error);
        });
        assert_eq!(
            calls.load(Ordering::SeqCst),
            2,
            "a failed reload should not retry"
        );
        let messages = messages.lock().unwrap();
        assert_eq!(messages.len(), 1, "failure should log once");
        assert_eq!(messages[0], "could not load the Logo: late failure");
    }

    #[test]
    fn rasterized_logo_dimensions_match_requested_physical_size() {
        let [width, height] = physical_size(Logo::logical_size(), 1.0);
        let image = load_image(width, height).expect("logo should load at 1.0");
        assert_eq!(image.size, [350, 184]);

        let [width, height] = physical_size(Logo::logical_size(), 2.0);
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
