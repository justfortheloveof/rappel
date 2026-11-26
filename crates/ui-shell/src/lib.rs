//! Adapter boundary for the egui user interface.
//!
//! Widgets translate egui events and core state; all policy stays in
//! `rappel-core`. The shell owns no clipboard or hotkey handles.

mod format;
mod input;
mod view;

use std::sync::mpsc;
use std::time::Instant;

use eframe::egui;
use egui_extras::{Size, StripBuilder};
use rappel_core::{
    Filter, Focus, History, Keyboard, MAX_WINDOW_HEIGHT, MAX_WINDOW_WIDTH, MIN_WINDOW_HEIGHT,
    MIN_WINDOW_WIDTH, RecencyTime, Settings, SettingsStore,
};

const ACCENT: egui::Color32 = egui::Color32::from_rgb(0x78, 0x50, 0xef);
const FILTER_ROW_HEIGHT: f32 = 36.0;
const GEAR_SIZE: f32 = 22.0;

/// A cloneable, cross-thread wake-up handle for adapters that change state.
///
/// Draining one signal calls `Context::request_repaint()` so foreign-thread
/// updates are picked up even when egui is otherwise idle.
#[derive(Clone, Debug)]
pub struct RepaintSignal {
    sender: mpsc::Sender<()>,
}

impl RepaintSignal {
    pub fn notify(&self) {
        let _ = self.sender.send(());
    }
}

/// Shell that renders the normal view and translates input through core policy.
pub struct UiShell {
    history: History,
    settings: Settings,
    store: Option<SettingsStore>,
    filter: Filter,
    keyboard: Keyboard,
    query: String,
    started: Instant,
    filter_id: egui::Id,
    gear_id: egui::Id,
    applied_focus: Option<Focus>,
    window_size_baseline: Option<(u32, u32)>,
    frames_seen: u8,
    repaint_tx: mpsc::Sender<()>,
    repaint_rx: mpsc::Receiver<()>,
}

impl UiShell {
    pub fn new(history: History, settings: Settings) -> Self {
        let mut filter = Filter::new(settings.filter_mode);
        filter.set_history(&history);
        let (repaint_tx, repaint_rx) = mpsc::channel();
        Self {
            history,
            settings,
            store: None,
            filter,
            keyboard: Keyboard::new(),
            query: String::new(),
            started: Instant::now(),
            filter_id: egui::Id::unique("rappel_filter"),
            gear_id: egui::Id::unique("rappel_gear"),
            applied_focus: None,
            window_size_baseline: None,
            frames_seen: 0,
            repaint_tx,
            repaint_rx,
        }
    }

    /// Wires settings persistence so a window resize is saved with the rest
    /// of the settings, in the core's single TOML file.
    pub fn with_store(history: History, settings: Settings, store: SettingsStore) -> Self {
        let mut shell = Self::new(history, settings);
        shell.store = Some(store);
        shell
    }

    pub fn history(&self) -> &History {
        &self.history
    }

    pub fn settings(&self) -> &Settings {
        &self.settings
    }

    /// Handle for a non-UI thread to wake the window when an event arrives.
    pub fn repaint_signal(&self) -> RepaintSignal {
        RepaintSignal {
            sender: self.repaint_tx.clone(),
        }
    }

    fn now(&self) -> RecencyTime {
        RecencyTime::new(self.started.elapsed())
    }

    /// Re-runs the core filter when the field's text changed.
    fn sync_query(&mut self) {
        if self.query.as_str() != self.filter.query() {
            self.filter.set_query(self.query.clone());
        }
    }

    /// Remembers a user resize through the core store; no separate window state.
    fn sync_window_size(&mut self, ctx: &egui::Context) {
        // The first frame can report the monitor size rather than the window.
        // Wait for the native rect (or a couple of settled frames) before
        // treating a size as something the user changed.
        let native_rect = ctx.input(|input| input.viewport().inner_rect);
        let settled = native_rect.is_some() || self.frames_seen >= 2;
        self.frames_seen = self.frames_seen.saturating_add(1);
        if !settled {
            return;
        }
        let size = native_rect
            .map(|rect| rect.size())
            .unwrap_or_else(|| ctx.viewport_rect().size());
        if size.x <= 0.0 || size.y <= 0.0 {
            return;
        }
        let width = (size.x.round() as u32).clamp(MIN_WINDOW_WIDTH, MAX_WINDOW_WIDTH);
        let height = (size.y.round() as u32).clamp(MIN_WINDOW_HEIGHT, MAX_WINDOW_HEIGHT);
        let Some(saved) = self.window_size_baseline else {
            self.window_size_baseline = Some((width, height));
            return;
        };
        if (width, height) == saved {
            return;
        }
        self.window_size_baseline = Some((width, height));

        let mut settings = self.settings.clone();
        settings.window_width = width;
        settings.window_height = height;
        if let Some(store) = &self.store
            && let Err(error) = store.save(&settings)
        {
            eprintln!("could not persist window size: {error}");
        }
        self.settings = settings;
    }
}

impl eframe::App for UiShell {
    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        while self.repaint_rx.try_recv().is_ok() {
            ctx.request_repaint();
        }
        self.sync_query();
        self.sync_window_size(ctx);

        let has_highlight = self.filter.highlight().is_some();
        input::classify(ctx, &mut self.keyboard, has_highlight);
        let focus = self.keyboard.focus();
        if self.applied_focus != Some(focus) {
            let id = match focus {
                Focus::Filter => self.filter_id,
                Focus::Gear => self.gear_id,
            };
            ctx.memory_mut(|memory| memory.request_focus(id));
            self.applied_focus = Some(focus);
        }
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let filter_id = self.filter_id;
        let gear_id = self.gear_id;
        let metadata = self.settings.left_pane_metadata;
        let percent = self.settings.left_pane_percent;
        let now = self.now();
        let query = &mut self.query;
        let filter = &self.filter;
        let history = &self.history;

        egui::CentralPanel::default_margins().show(ui, |ui| {
            StripBuilder::new(ui)
                .size(Size::exact(FILTER_ROW_HEIGHT))
                .size(Size::remainder())
                .vertical(|mut strip| {
                    strip.cell(|ui| view::filter_row(ui, query, filter_id, gear_id));
                    strip.cell(|ui| {
                        let area = ui.available_rect_before_wrap();
                        let left_width = (area.width() * f32::from(percent) / 100.0).floor();
                        let right_width = (area.width() - left_width).max(0.0);
                        ui.spacing_mut().item_spacing.x = 0.0;
                        StripBuilder::new(ui)
                            .size(Size::exact(left_width))
                            .size(Size::exact(right_width))
                            .horizontal(|mut strip| {
                                strip.cell(|ui| {
                                    view::left_pane(ui, filter, history, now, metadata);
                                });
                                strip.cell(|ui| view::right_pane(ui, filter, history, now));
                            });
                        view::draw_divider(ui, area, left_width);
                    });
                });
        });
    }
}
