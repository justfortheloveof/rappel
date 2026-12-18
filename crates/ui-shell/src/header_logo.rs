//! Settings-header Logo texture.

use eframe::egui;

use crate::logo;

pub(crate) const LOGICAL_HEIGHT: f32 = 56.0;

pub(crate) fn logical_width() -> f32 {
    (LOGICAL_HEIGHT as f64 * logo::LOGICAL_WIDTH / logo::LOGICAL_HEIGHT) as f32
}

fn physical_size(pixels_per_point: f32) -> [u32; 2] {
    let width = (logical_width() * pixels_per_point).round().max(1.0) as u32;
    let height = (LOGICAL_HEIGHT * pixels_per_point).round().max(1.0) as u32;
    [width, height]
}

#[derive(Default)]
pub(crate) struct HeaderLogo {
    state: LogoState,
}

#[derive(Default)]
enum LogoState {
    #[default]
    NotLoaded,
    Ready {
        pixels_per_point: f32,
        texture: egui::TextureHandle,
    },
    Failed,
}

impl HeaderLogo {
    pub(crate) fn texture(
        &mut self,
        ctx: &egui::Context,
        pixels_per_point: f32,
    ) -> Option<&egui::TextureHandle> {
        self.texture_with(ctx, pixels_per_point, logo::load_image)
    }

    fn texture_with(
        &mut self,
        ctx: &egui::Context,
        pixels_per_point: f32,
        load: impl FnOnce(u32, u32) -> Result<egui::ColorImage, String>,
    ) -> Option<&egui::TextureHandle> {
        let needs_load = match &self.state {
            LogoState::Ready {
                pixels_per_point: built_for,
                ..
            } if *built_for == pixels_per_point => false,
            LogoState::Failed => return None,
            LogoState::NotLoaded | LogoState::Ready { .. } => true,
        };
        if needs_load {
            let [width, height] = physical_size(pixels_per_point);
            match load(width, height) {
                Ok(image) => {
                    let texture = ctx.load_texture(
                        "rappel-settings-header-logo",
                        image,
                        egui::TextureOptions::LINEAR,
                    );
                    self.state = LogoState::Ready {
                        pixels_per_point,
                        texture,
                    };
                }
                Err(error) => {
                    tracing::error!("could not load settings header logo: {error}");
                    self.state = LogoState::Failed;
                    return None;
                }
            }
        }
        match &self.state {
            LogoState::Ready { texture, .. } => Some(texture),
            LogoState::NotLoaded | LogoState::Failed => None,
        }
    }

    #[cfg(test)]
    fn cached_texture(&self) -> Option<&egui::TextureHandle> {
        match &self.state {
            LogoState::Ready { texture, .. } => Some(texture),
            LogoState::NotLoaded | LogoState::Failed => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use eframe::egui;

    use super::HeaderLogo;

    fn solid_image(width: u32, height: u32) -> Result<egui::ColorImage, String> {
        Ok(egui::ColorImage::filled(
            [width as usize, height as usize],
            egui::Color32::WHITE,
        ))
    }

    #[test]
    fn header_logo_texture_is_created_at_physical_size() {
        for (pixels_per_point, expected) in [(1.0, [107, 56]), (1.5, [160, 84]), (2.0, [213, 112])]
        {
            let ctx = egui::Context::default();
            let mut logo = HeaderLogo::default();
            logo.texture_with(&ctx, pixels_per_point, solid_image)
                .expect("texture should load");
            assert_eq!(
                logo.cached_texture().expect("ready logo").size(),
                expected,
                "unexpected physical texture size at {pixels_per_point}"
            );
        }
    }

    #[test]
    fn header_logo_texture_is_reused_and_reloads_when_the_ratio_changes() {
        let ctx = egui::Context::default();
        let mut logo = HeaderLogo::default();
        let mut requested = Vec::new();
        logo.texture_with(&ctx, 1.0, |width, height| {
            requested.push((width, height));
            solid_image(width, height)
        })
        .expect("texture should load at 1.0");
        let first_id = logo.cached_texture().expect("ready logo").id();
        assert_eq!(requested, [(107, 56)]);

        logo.texture_with(&ctx, 1.0, |_, _| {
            panic!("the same ratio should reuse the cached texture")
        })
        .expect("cached texture should be reused");
        assert_eq!(logo.cached_texture().expect("ready logo").id(), first_id);
        assert_eq!(logo.cached_texture().expect("ready logo").size(), [107, 56]);

        logo.texture_with(&ctx, 2.0, |width, height| {
            requested.push((width, height));
            solid_image(width, height)
        })
        .expect("texture should reload at 2.0");
        assert_eq!(requested, [(107, 56), (213, 112)]);
        assert_ne!(logo.cached_texture().expect("ready logo").id(), first_id);
        assert_eq!(
            logo.cached_texture().expect("ready logo").size(),
            [213, 112]
        );
    }

    struct CountingSubscriber {
        events: Arc<AtomicUsize>,
    }

    impl tracing::Subscriber for CountingSubscriber {
        fn enabled(&self, _metadata: &tracing::Metadata<'_>) -> bool {
            true
        }

        fn new_span(&self, _span: &tracing::span::Attributes<'_>) -> tracing::span::Id {
            tracing::span::Id::from_u64(1)
        }

        fn record(&self, _span: &tracing::span::Id, _values: &tracing::span::Record<'_>) {}

        fn record_follows_from(&self, _span: &tracing::span::Id, _follows: &tracing::span::Id) {}

        fn event(&self, _event: &tracing::Event<'_>) {
            self.events.fetch_add(1, Ordering::SeqCst);
        }

        fn enter(&self, _span: &tracing::span::Id) {}

        fn exit(&self, _span: &tracing::span::Id) {}
    }

    #[test]
    fn header_logo_failure_is_logged_once_and_never_retried() {
        let ctx = egui::Context::default();
        let mut logo = HeaderLogo::default();
        let calls = Arc::new(AtomicUsize::new(0));
        let events = Arc::new(AtomicUsize::new(0));
        let subscriber = CountingSubscriber {
            events: Arc::clone(&events),
        };
        tracing::subscriber::with_default(subscriber, || {
            for pixels_per_point in [1.0, 1.0, 2.0] {
                let outcome = logo.texture_with(&ctx, pixels_per_point, |_, _| {
                    calls.fetch_add(1, Ordering::SeqCst);
                    Err("cannot rasterize".to_owned())
                });
                assert!(outcome.is_none());
            }
        });
        assert_eq!(calls.load(Ordering::SeqCst), 1, "failure should not retry");
        assert_eq!(events.load(Ordering::SeqCst), 1, "failure should log once");
        assert!(logo.cached_texture().is_none());
    }
}
