//! The highlighted row's colour tests.

use eframe::egui::{Color32, Visuals};

use crate::view::highlight_colors;
use crate::{ACCENT, ACCENT_ALPHA};

/// The theme's name, so a failure says which theme broke.
fn theme_name(visuals: &Visuals) -> &'static str {
    if visuals.dark_mode { "dark" } else { "light" }
}

#[test]
fn a_restorable_highlighted_row_takes_the_accent_band_bar_and_brightened_ink() {
    for visuals in [Visuals::dark(), Visuals::light()] {
        let colors = highlight_colors(&visuals, true);
        let theme = theme_name(&visuals);
        assert_eq!(colors.bar, ACCENT, "the {theme} bar is not the accent");
        assert_eq!(
            colors.band.to_srgba_unmultiplied(),
            [ACCENT.r(), ACCENT.g(), ACCENT.b(), ACCENT_ALPHA],
            "the {theme} band is not the accent at the named alpha"
        );
        assert_eq!(
            colors.ink, visuals.widgets.hovered.fg_stroke.color,
            "the {theme} ink is not the brightened ink"
        );
    }
}

#[test]
fn a_view_only_highlighted_row_takes_the_theme_neutral_band_bar_and_normal_ink() {
    for visuals in [Visuals::dark(), Visuals::light()] {
        let colors = highlight_colors(&visuals, false);
        let theme = theme_name(&visuals);
        let neutral = visuals.widgets.noninteractive.fg_stroke.color;
        assert_eq!(
            colors.bar, neutral,
            "the {theme} bar is not the theme's normal-text neutral"
        );
        // egui stores translucent colours premultiplied, so the neutral at the
        // wash's alpha is built the same way egui builds it: reading the band
        // back unmultiplied loses up to a step on some channels.
        let expected_band =
            Color32::from_rgba_unmultiplied(neutral.r(), neutral.g(), neutral.b(), ACCENT_ALPHA);
        assert_eq!(
            colors.band, expected_band,
            "the {theme} band is not the neutral at the named alpha"
        );
        assert_eq!(
            colors.ink, visuals.widgets.inactive.fg_stroke.color,
            "the {theme} ink is not the normal ink"
        );
    }
}

#[test]
fn every_highlighted_row_tone_keeps_the_accent_wash_alpha_in_both_themes() {
    for visuals in [Visuals::dark(), Visuals::light()] {
        for restorable in [true, false] {
            let band = highlight_colors(&visuals, restorable).band;
            assert_eq!(
                band.to_srgba_unmultiplied()[3],
                ACCENT_ALPHA,
                "the {} band of a {} row is not at the accent wash's alpha",
                theme_name(&visuals),
                if restorable {
                    "Restorable"
                } else {
                    "View-only"
                },
            );
        }
    }
}
