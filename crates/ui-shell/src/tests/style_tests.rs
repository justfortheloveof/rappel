//! The installed style's scroll bar tests.

use eframe::egui::{Context, Theme};

use crate::{install_style, scroll_content_margin};

/// The scroll bar contract in both themes: hovering or dragging widens it to
/// 8 px without changing its ink or opacity, and the shared right content
/// margin leaves an 8 px band plus the 2 px gap.
#[test]
fn the_installed_style_narrows_and_freezes_the_scroll_bar() {
    let ctx = Context::default();
    install_style(&ctx);
    assert_eq!(
        scroll_content_margin().right,
        10,
        "the reserved right content margin is not the 8 px bar plus the 2 px gap"
    );
    for theme in [Theme::Dark, Theme::Light] {
        let style = ctx.style_of(theme);
        let scroll = style.spacing.scroll;
        assert_eq!(scroll.bar_width, 8.0, "{theme:?} hover width is not 8 px");
        assert_eq!(
            scroll.floating_width, 2.0,
            "{theme:?} resting width changed from the 2 px preset"
        );
        assert_eq!(
            scroll.dormant_handle_opacity, 0.5,
            "{theme:?} dormant thumb is not at half opacity"
        );
        assert_eq!(
            scroll.interact_handle_opacity, scroll.active_handle_opacity,
            "{theme:?} hovering or dragging changes the handle opacity"
        );
        let inactive_ink = style.visuals.widgets.inactive.fg_stroke.color;
        assert_eq!(
            style.visuals.widgets.hovered.fg_stroke.color, inactive_ink,
            "{theme:?} hovered widget ink is not the inactive ink"
        );
        assert_eq!(
            style.visuals.widgets.active.fg_stroke.color, inactive_ink,
            "{theme:?} active widget ink is not the inactive ink"
        );
    }
}
