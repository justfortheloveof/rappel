//! The highlighted row's colour tests.

use eframe::egui::{Color32, Visuals};

use crate::view::highlight_colors;
use crate::{ACCENT, ACCENT_ALPHA};

/// The theme's name, so a failure says which theme broke.
fn theme_name(visuals: &Visuals) -> &'static str {
    if visuals.dark_mode { "dark" } else { "light" }
}

/// The band's expected colour: `tone` at the accent wash's alpha. egui stores
/// translucent colours premultiplied, so the expectation is built with egui's
/// own constructor and compared in that stored form.
fn expected_band(tone: Color32) -> Color32 {
    Color32::from_rgba_unmultiplied(tone.r(), tone.g(), tone.b(), ACCENT_ALPHA)
}

/// The rim's expected colour: `tone` lightened 60% toward white per channel,
/// rounded, at alpha 30, built with egui's own constructor so it compares in
/// the stored premultiplied form.
fn expected_rim(tone: Color32) -> Color32 {
    let lighten =
        |channel: u8| (f32::from(channel) + (255.0 - f32::from(channel)) * 0.6).round() as u8;
    Color32::from_rgba_unmultiplied(lighten(tone.r()), lighten(tone.g()), lighten(tone.b()), 30)
}

#[test]
fn a_restorable_highlighted_row_takes_the_accent_band_bar_and_pure_ink() {
    for visuals in [Visuals::dark(), Visuals::light()] {
        let colors = highlight_colors(&visuals, true);
        let theme = theme_name(&visuals);
        assert_eq!(colors.bar, ACCENT, "the {theme} bar is not the accent");
        assert_eq!(
            colors.band,
            expected_band(ACCENT),
            "the {theme} band is not the accent at the named alpha"
        );
        let expected_ink = if visuals.dark_mode {
            Color32::WHITE
        } else {
            Color32::BLACK
        };
        assert_eq!(
            colors.ink, expected_ink,
            "the {theme} ink is not the expected pure ink"
        );
        let expected_rim = Color32::from_rgba_unmultiplied(201, 185, 249, 30);
        assert_eq!(
            colors.rim, expected_rim,
            "the {theme} rim is not the accent lightened 60% toward white at alpha 30"
        );
        assert_eq!(colors.rim.a(), 30, "the {theme} rim is not at alpha 30");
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
        assert_eq!(
            colors.band,
            expected_band(neutral),
            "the {theme} band is not the neutral at the named alpha"
        );
        assert_eq!(
            colors.ink, visuals.widgets.inactive.fg_stroke.color,
            "the {theme} ink is not the normal ink"
        );
        assert_eq!(
            colors.rim,
            expected_rim(neutral),
            "the {theme} rim is not the neutral lightened 60% toward white at alpha 30"
        );
        assert_eq!(colors.rim.a(), 30, "the {theme} rim is not at alpha 30");
    }
}

#[test]
fn every_highlighted_row_tone_keeps_the_accent_wash_alpha_in_both_themes() {
    for visuals in [Visuals::dark(), Visuals::light()] {
        for restorable in [true, false] {
            let band = highlight_colors(&visuals, restorable).band;
            assert_eq!(
                band.a(),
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
