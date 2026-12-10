//! Permanent notification-area icon: created and held on the UI thread.

use rappel_ui_shell::ACCENT;
use tray_icon::menu::{Menu, MenuEvent, MenuId, MenuItem};
use tray_icon::{Icon, MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent};

/// The notification-area icon for the life of the process.
///
/// `tray-icon` needs an event loop running on the thread that creates the
/// icon, so this value is created on the UI thread, which already pumps
/// win32 messages, and never moves off it: `TrayIcon` is an `Rc`, not
/// `Send` or `Sync`. There is no explicit removal call: dropping the last
/// `TrayIcon` runs the OS delete, so the icon disappears when the app is
/// dropped on exit.
pub(crate) struct TrayAdapter {
    // Never read: it is held for its drop, which runs the OS removal.
    #[allow(dead_code)]
    icon: TrayIcon,
}

impl TrayAdapter {
    /// Creates the icon on the calling thread.
    pub(crate) fn start() -> Result<Self, String> {
        let icon = Icon::from_rgba(arrow_rgba().to_vec(), ICON_WIDTH, ICON_HEIGHT)
            .map_err(|error| format!("tray icon: {error}"))?;
        // `&` is muda's accelerator marker: it makes Alt+Q pick the item while
        // the menu is open.
        let quit = MenuItem::with_id(MenuId::new(QUIT_ID), "&Quit", true, None);
        let menu = Menu::with_items(&[&quit]).map_err(|error| format!("tray menu: {error}"))?;
        let icon = TrayIconBuilder::new()
            .with_icon(icon)
            .with_tooltip("Rappel")
            // Right-click only: the menu is the Quit route, and a left-click
            // summons the window instead of opening it.
            .with_menu(Box::new(menu))
            .with_menu_on_left_click(false)
            .build()
            .map_err(|error| format!("tray icon: {error}"))?;
        Ok(Self { icon })
    }

    /// Takes a left-button-up click, ignoring press, double-click, right- and
    /// middle-click, scroll and drag events.
    pub(crate) fn try_take_click(&self) -> bool {
        while let Ok(event) = TrayIconEvent::receiver().try_recv() {
            match event {
                TrayIconEvent::Click {
                    button,
                    button_state,
                    ..
                } if button == MouseButton::Left && button_state == MouseButtonState::Up => {
                    return true;
                }
                // The event type is non-exhaustive: every other event is
                // ignored.
                _ => {}
            }
        }
        false
    }

    /// Takes the Quit item's selection, ignoring every other menu id.
    pub(crate) fn try_take_quit(&self) -> bool {
        while let Ok(event) = MenuEvent::receiver().try_recv() {
            match event.id() {
                id if *id == QUIT_ID => return true,
                // The menu's ids are open: every other id is ignored.
                _ => {}
            }
        }
        false
    }
}

const ICON_WIDTH: u32 = 32;
const ICON_HEIGHT: u32 = 32;

/// The menu item's id, matched against the polled menu events.
const QUIT_ID: &str = "quit";

/// The ui-shell accent as the RGB byte triple `arrow_rgba()` writes.
const ACCENT_RGB: [u8; 3] = [ACCENT.r(), ACCENT.g(), ACCENT.b()];

/// The painted x-range of each row of the left-pointing arrow: a triangular
/// head with its single-pixel tip at the left edge, a shaft reaching the
/// right edge, and blank margin rows around it.
const ARROW_ROWS: [(u8, u8); ICON_HEIGHT as usize] = [
    (0, 0),
    (0, 0),
    (0, 0),
    (0, 0),
    (12, 13),
    (11, 13),
    (10, 13),
    (9, 13),
    (8, 13),
    (7, 13),
    (6, 13),
    (5, 13),
    (4, 32),
    (3, 32),
    (2, 32),
    (1, 32),
    (0, 32),
    (1, 32),
    (2, 32),
    (3, 32),
    (4, 32),
    (5, 13),
    (6, 13),
    (7, 13),
    (8, 13),
    (9, 13),
    (10, 13),
    (11, 13),
    (12, 13),
    (0, 0),
    (0, 0),
    (0, 0),
];

/// The 32x32 RGBA buffer for the arrow, painted where `ARROW_ROWS` says.
const fn arrow_rgba() -> [u8; 4096] {
    let mut rgba = [0u8; 4096];
    let mut row = 0;
    while row < ICON_HEIGHT as usize {
        let (start, end) = ARROW_ROWS[row];
        let mut x = start;
        while x < end {
            let pixel = (row * ICON_WIDTH as usize + x as usize) * 4;
            rgba[pixel] = ACCENT_RGB[0];
            rgba[pixel + 1] = ACCENT_RGB[1];
            rgba[pixel + 2] = ACCENT_RGB[2];
            rgba[pixel + 3] = 0xFF;
            x += 1;
        }
        row += 1;
    }
    rgba
}

#[cfg(test)]
mod tests {
    use super::{ARROW_ROWS, ICON_WIDTH, arrow_rgba};

    /// The x positions of the painted pixels of one row.
    fn painted(row: usize) -> Vec<usize> {
        arrow_rgba()
            .chunks(4)
            .skip(row * ICON_WIDTH as usize)
            .take(ICON_WIDTH as usize)
            .enumerate()
            .filter(|(_, pixel)| pixel[3] == 0xFF)
            .map(|(x, _)| x)
            .collect()
    }

    #[test]
    fn the_arrow_points_left_with_its_tip_at_the_left_edge() {
        // Blank margins above and below the glyph.
        for row in [0, 1, 2, 3, 29, 30, 31] {
            assert!(painted(row).is_empty());
        }
        // The head's corners are single pixels at its right end.
        assert_eq!(painted(4), vec![12]);
        assert_eq!(painted(28), vec![12]);
        // The centre row spans the full width: tip at column 0, shaft to 31.
        assert_eq!(painted(16), (0..32).collect::<Vec<_>>());
        // Column 0 belongs to the tip alone.
        for row in (0..16).chain(17..32) {
            assert!(!painted(row).contains(&0));
        }
        // Every shaft row reaches the right edge.
        for row in 12..=20 {
            assert!(painted(row).contains(&31));
        }
    }

    #[test]
    fn the_design_table_matches_the_icon_dimensions() {
        // The row count is pinned at compile time: the array's length is
        // sized from `ICON_HEIGHT`. Here the x-ranges meet the width.
        for (start, end) in ARROW_ROWS {
            assert!(start <= end);
            assert!(end <= ICON_WIDTH as u8);
        }
    }

    #[test]
    fn the_glyph_is_symmetric_about_its_centre_row() {
        // Row r mirrors about the centre row 16 onto row 32 - r. Rows 1 to
        // 16 cover every mirrored pair on the canvas once; row 0's mirror
        // falls off the canvas, and its empty margins are pinned above.
        for row in 1..=16 {
            assert_eq!(painted(row), painted(32 - row));
        }
    }

    #[test]
    fn painted_pixels_are_the_accent_and_the_rest_is_transparency() {
        for pixel in arrow_rgba().chunks(4) {
            if pixel[3] == 0xFF {
                assert_eq!(pixel, &[0x78, 0x50, 0xEF, 0xFF]);
            } else {
                assert_eq!(pixel, &[0, 0, 0, 0]);
            }
        }
    }
}
