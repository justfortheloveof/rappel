//! The accent colour tests.

use crate::{ACCENT, ACCENT_ALPHA, accent_fill};

#[test]
fn the_accent_fill_matches_the_accent_channels_and_the_named_alpha() {
    let fill = accent_fill();
    // egui stores translucent colours premultiplied, so the fill's own channels
    // are read back unmultiplied before the comparison: they must be the accent
    // constant's channels at the family's named alpha.
    assert_eq!(
        fill.to_srgba_unmultiplied(),
        [ACCENT.r(), ACCENT.g(), ACCENT.b(), ACCENT_ALPHA],
        "the fill is not the accent at the named alpha"
    );
}
