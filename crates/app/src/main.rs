//! Composition root: load policy from the core, pick the native window, run the UI.

use eframe::egui;
use rappel_core::{
    History, MAX_WINDOW_HEIGHT, MAX_WINDOW_WIDTH, MIN_WINDOW_HEIGHT, MIN_WINDOW_WIDTH,
    SettingsStore,
};
use rappel_ui_shell::UiShell;

fn main() -> eframe::Result {
    let store = SettingsStore::default_path();
    let settings = store.as_ref().map(SettingsStore::load).unwrap_or_default();

    let viewport = egui::ViewportBuilder::default()
        .with_title("Rappel")
        .with_inner_size([settings.window_width as f32, settings.window_height as f32])
        .with_min_inner_size([MIN_WINDOW_WIDTH as f32, MIN_WINDOW_HEIGHT as f32])
        .with_max_inner_size([MAX_WINDOW_WIDTH as f32, MAX_WINDOW_HEIGHT as f32]);
    let options = eframe::NativeOptions {
        viewport,
        renderer: eframe::Renderer::Glow,
        persist_window: false,
        ..Default::default()
    };

    eframe::run_native(
        "Rappel",
        options,
        Box::new(move |cc| {
            rappel_ui_shell::install_fonts(&cc.egui_ctx);
            let history = History::new();
            let app = match store {
                Some(store) => UiShell::with_store(history, settings, store),
                None => UiShell::new(history, settings),
            };
            Ok(Box::new(app))
        }),
    )
}
