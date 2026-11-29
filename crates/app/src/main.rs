//! Composition root: load policy from the core, wire both adapters, run the UI.

#![cfg_attr(
    not(any(test, debug_assertions, feature = "dev-console")),
    windows_subsystem = "windows"
)]

#[cfg(target_os = "windows")]
use std::time::Duration;
use std::time::Instant;

use eframe::egui;
use rappel_core::{History, MIN_WINDOW_HEIGHT, MIN_WINDOW_WIDTH, SettingsStore};
use rappel_ui_shell::UiShell;

#[cfg(target_os = "windows")]
use rappel_windows_shell::{ClipboardWriteRequest, WakeSignal, WindowsShell, clock_since};
#[cfg(target_os = "windows")]
use std::sync::Arc;

struct App {
    shell: UiShell,
    #[cfg(target_os = "windows")]
    windows: WindowsShell,
    #[cfg(target_os = "windows")]
    hidden: bool,
}

impl App {
    /// Moves OS events into core state. The OS side stays here; the decisions
    /// live in the core and in [`UiShell`].
    #[cfg(target_os = "windows")]
    fn drain_os_events(&mut self, ctx: &egui::Context) {
        if self.windows.try_take_hotkey() {
            if self.hidden {
                self.shell.hotkey_pressed(ctx);
                self.hidden = false;
            } else {
                self.shell.hotkey_pressed_while_open(ctx);
            }
        }
        while let Some(capture) = self.windows.try_take_capture() {
            self.shell.accept_capture(capture.into());
        }
    }

    #[cfg(target_os = "windows")]
    fn flush_writes(&mut self) {
        while let Some(write) = self.shell.take_pending_write() {
            let request = ClipboardWriteRequest::new(write.text, write.kind);
            if let Err(error) = self.windows.write(request) {
                eprintln!("clipboard write failed: {error}");
            }
        }
    }

    #[cfg(target_os = "windows")]
    fn flush_hotkey_changes(&mut self) {
        while let Some(change) = self.shell.take_hotkey_change() {
            let registration = self
                .windows
                .rebind_hotkey(&change.previous, &change.current);
            self.shell.report_hotkey_registration(registration);
        }
    }

    /// Hands shell-staged commands to the adapters. Called after both `logic`
    /// and `ui` so a selection made on the frame the window hides still writes.
    #[cfg(target_os = "windows")]
    fn flush_shell_commands(&mut self) {
        self.flush_writes();
        self.flush_hotkey_changes();
    }
}

impl eframe::App for App {
    fn logic(&mut self, ctx: &egui::Context, frame: &mut eframe::Frame) {
        // Draining the repaint channel is what turns a foreign-thread capture
        // into a fresh frame; do that before polling the adapters for this one.
        self.shell.logic(ctx, frame);
        #[cfg(target_os = "windows")]
        {
            self.drain_os_events(ctx);
            if self.shell.take_hidden_request() {
                self.hidden = true;
            }
            if self.hidden {
                // Hidden windows are painted at a throttled rate; keep asking
                // for frames so the global hotkey is still polled.
                ctx.request_repaint_after(Duration::from_millis(100));
            }
            self.flush_shell_commands();
        }
    }

    fn ui(&mut self, ui: &mut egui::Ui, frame: &mut eframe::Frame) {
        self.shell.ui(ui, frame);
        #[cfg(target_os = "windows")]
        self.flush_shell_commands();
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        #[cfg(target_os = "windows")]
        self.windows.shutdown();
    }
}

fn main() -> eframe::Result {
    let store = SettingsStore::default_path();
    let settings = store.as_ref().map(SettingsStore::load).unwrap_or_default();

    let viewport = egui::ViewportBuilder::default()
        .with_title("Rappel")
        .with_inner_size([settings.window_width as f32, settings.window_height as f32])
        .with_min_inner_size([MIN_WINDOW_WIDTH as f32, MIN_WINDOW_HEIGHT as f32]);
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

            let origin = Instant::now();
            let shell = match store {
                Some(store) => UiShell::with_store(History::new(), settings.clone(), store, origin),
                None => UiShell::with_origin(History::new(), settings.clone(), origin),
            };

            #[cfg(target_os = "windows")]
            {
                let mut shell = shell;
                let mut windows = WindowsShell::new(settings.clone(), clock_since(origin));
                let signal = shell.repaint_signal();
                let wake: WakeSignal = Arc::new(move || signal.notify());
                if let Err(error) = windows.start(wake) {
                    eprintln!("clipboard monitor did not start: {error}");
                }
                let registration = windows.start_hotkey(&settings.hotkey);
                shell.report_hotkey_registration(registration);

                Ok(Box::new(App {
                    shell,
                    windows,
                    hidden: false,
                }))
            }
            #[cfg(not(target_os = "windows"))]
            {
                Ok(Box::new(App { shell }))
            }
        }),
    )
}
