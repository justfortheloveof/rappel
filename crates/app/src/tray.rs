//! Permanent notification-area icon: created and held on the UI thread.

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

const ICON_WIDTH: u32 = 16;
const ICON_HEIGHT: u32 = 16;

/// The menu item's id, matched against the polled menu events.
const QUIT_ID: &str = "quit";

/// The app accent, matching the UI.
const PURPLE: [u8; 3] = [0x78, 0x50, 0xEF];

/// The painted x-range of each row of the left-pointing arrow: a triangular
/// head with its tip at the left, a shaft, and blank margin rows around it.
const ARROW_ROWS: [(u8, u8); 16] = [
    (0, 0),
    (0, 0),
    (5, 6),
    (4, 6),
    (3, 6),
    (2, 6),
    (2, 14),
    (1, 14),
    (1, 14),
    (2, 14),
    (2, 6),
    (3, 6),
    (4, 6),
    (5, 6),
    (0, 0),
    (0, 0),
];

/// The 16x16 RGBA buffer for the arrow, painted where `ARROW_ROWS` says.
const fn arrow_rgba() -> [u8; 1024] {
    let mut rgba = [0u8; 1024];
    let mut row = 0;
    while row < ICON_WIDTH as usize {
        let (start, end) = ARROW_ROWS[row];
        let mut x = start;
        while x < end {
            let pixel = (row * ICON_WIDTH as usize + x as usize) * 4;
            rgba[pixel] = PURPLE[0];
            rgba[pixel + 1] = PURPLE[1];
            rgba[pixel + 2] = PURPLE[2];
            rgba[pixel + 3] = 0xFF;
            x += 1;
        }
        row += 1;
    }
    rgba
}

#[cfg(test)]
mod tests {
    use super::arrow_rgba;

    /// The x positions of the painted pixels of one row.
    fn painted(row: usize) -> Vec<usize> {
        arrow_rgba()
            .chunks(4)
            .skip(row * 16)
            .take(16)
            .enumerate()
            .filter(|(_, pixel)| pixel[3] == 0xFF)
            .map(|(x, _)| x)
            .collect()
    }

    #[test]
    fn the_arrow_points_left_with_its_tip_at_the_centre() {
        assert!(painted(0).is_empty());
        assert_eq!(painted(2), vec![5]);
        assert_eq!(painted(7), (1..=13).collect::<Vec<_>>());
        assert_eq!(painted(8), painted(7));
        assert_eq!(painted(13), vec![5]);
        assert!(painted(15).is_empty());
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
