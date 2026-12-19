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
        let logo = rappel_ui_shell::Logo::rasterize_fitted(ICON_WIDTH, ICON_HEIGHT)
            .map_err(|error| format!("tray icon: {error}"))?;
        let icon = Icon::from_rgba(logo.rgba, logo.width, logo.height)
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
