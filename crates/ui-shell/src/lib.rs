//! Adapter boundary for the egui user interface.
//!
//! Widgets translate egui events and core state; all policy stays in
//! `rappel-core`. The shell owns no clipboard or hotkey handles.

mod format;
mod input;
mod layout;
mod view;

use std::sync::mpsc;
use std::time::Instant;

use eframe::egui;
use egui_extras::{Size, StripBuilder};
use rappel_core::{
    AppAction, ClipboardWrite, Filter, Focus, History, KeyCommand, Keyboard, MAX_WINDOW_HEIGHT,
    MAX_WINDOW_WIDTH, MIN_WINDOW_HEIGHT, MIN_WINDOW_WIDTH, RecencyTime, Selection, Settings,
    SettingsStore,
};

use crate::layout::{COLLAPSE_ZONE, MIN_PANE_WIDTH};
use crate::view::{LeftPaneView, PaneEvent, PaneGesture};

const ACCENT: egui::Color32 = egui::Color32::from_rgb(0x78, 0x50, 0xef);
const FILTER_ROW_HEIGHT: f32 = 36.0;
const GEAR_SIZE: f32 = 22.0;

/// Named family holding the bundled bold face used for matched characters.
pub const BOLD_FONT_NAME: &str = "rappel-bold";

/// Installs the bold face; egui 0.37 has no font-weight field, so
/// `RichText::strong()` only changes colour and bold needs a separate face.
pub fn install_fonts(ctx: &egui::Context) {
    ctx.add_font(egui::FontInsert::new(
        BOLD_FONT_NAME,
        egui::FontData::from_static(include_bytes!("../assets/NotoSans-Bold.ttf")),
        vec![egui::InsertFontFamily {
            family: egui::FontFamily::Name(BOLD_FONT_NAME.into()),
            priority: egui::FontPriority::Highest,
        }],
    ));
}

/// A write the later OS adapter must perform, with the core's guard policy.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PendingWrite {
    pub text: String,
    pub recency: RecencyTime,
    pub kind: ClipboardWrite,
}

/// Which grip is being dragged, so it can stay visually active.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(crate) enum DragState {
    #[default]
    None,
    Divider,
    Grip,
}

impl DragState {
    /// How close to the widest usable pane a drag collapses the right pane.
    fn collapse_zone(self) -> f32 {
        match self {
            Self::Divider => COLLAPSE_ZONE,
            Self::Grip | Self::None => 0.0,
        }
    }
}

/// The identity of the highlight, not just its rank: a new top hit at rank 0
/// still needs both panes to reset their scroll.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
struct HighlightSnapshot {
    rank: Option<usize>,
    entry: Option<usize>,
}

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
    pending_write: Option<PendingWrite>,
    right_collapsed: bool,
    drag: DragState,
    previous_highlight: HighlightSnapshot,
    scroll_left: bool,
    scroll_right_top: bool,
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
            pending_write: None,
            right_collapsed: false,
            drag: DragState::None,
            previous_highlight: HighlightSnapshot::default(),
            scroll_left: false,
            scroll_right_top: false,
        }
    }

    /// Wires settings persistence so window and pane changes are saved with
    /// the rest of the settings, in the core's single TOML file.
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

    /// The guarded write staged by Enter or a double click, for the OS adapter.
    pub fn take_pending_write(&mut self) -> Option<PendingWrite> {
        self.pending_write.take()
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

    fn save_settings(&self) {
        if let Some(store) = &self.store
            && let Err(error) = store.save(&self.settings)
        {
            eprintln!("could not persist settings: {error}");
        }
    }

    /// Visible left-pane rows, used as the core's paging step.
    fn page_size(&self, ctx: &egui::Context) -> usize {
        let row_height = ctx.style_of(ctx.theme()).spacing.interact_size.y.max(1.0);
        let available = ctx.viewport_rect().height() - FILTER_ROW_HEIGHT - 20.0;
        ((available / row_height).floor() as usize).max(1)
    }

    fn apply_action(&mut self, ctx: &egui::Context, action: AppAction) {
        match action {
            AppAction::MoveHighlight(navigation) => {
                let page_size = self.page_size(ctx);
                self.filter.move_highlight(navigation, page_size);
            }
            AppAction::ToggleFilterMode => self.filter.toggle_mode(),
            AppAction::Select => self.select_and_close(ctx),
            AppAction::Close => ctx.send_viewport_cmd(egui::ViewportCommand::Close),
            // Focus is already moved by the core classifier and applied below;
            // settings and clipboard keys belong to later tickets.
            _ => {}
        }
    }

    /// Commits the highlighted entry and closes the window on success.
    fn select_and_close(&mut self, ctx: &egui::Context) {
        if self.commit_highlighted() {
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
    }

    /// The one Selection path for Enter and double click.
    fn commit_highlighted(&mut self) -> bool {
        let Some(result) = self.filter.highlighted().cloned() else {
            return false;
        };
        let selection = Selection::new(result.entry_index(), self.now());
        let Ok(promotion) = self.history.select(selection) else {
            return false;
        };
        let kind = AppAction::Select
            .clipboard_write_kind()
            .expect("Select is always guarded");
        self.pending_write = Some(PendingWrite {
            text: promotion.text,
            recency: promotion.recency,
            kind,
        });
        true
    }

    fn highlight_snapshot(&self) -> HighlightSnapshot {
        HighlightSnapshot {
            rank: self.filter.highlight(),
            entry: self.filter.highlighted().map(|result| result.entry_index()),
        }
    }

    fn handle_pane_event(&mut self, ctx: &egui::Context, event: PaneEvent, area: egui::Rect) {
        match event {
            PaneEvent::EntryClicked(rank) => self.filter.set_highlight(rank),
            PaneEvent::EntryDoubleClicked(rank) => {
                self.filter.set_highlight(rank);
                self.select_and_close(ctx);
            }
            PaneEvent::CycleMetadata => {
                self.settings.left_pane_metadata = next_metadata(self.settings.left_pane_metadata);
                self.save_settings();
            }
            PaneEvent::ToggleRightPane => self.toggle_right_pane(area),
        }
    }

    fn toggle_right_pane(&mut self, area: egui::Rect) {
        let visible = layout::pane_layout(
            area.width(),
            self.settings.left_pane_percent,
            self.right_collapsed,
        )
        .right_visible;
        if visible {
            self.right_collapsed = true;
            return;
        }
        self.right_collapsed = false;
        let max_left_percent =
            layout::percent_from_width((area.width() - MIN_PANE_WIDTH).max(0.0), area.width());
        if self.settings.left_pane_percent > max_left_percent {
            self.settings.left_pane_percent = max_left_percent;
            self.save_settings();
        }
    }

    fn handle_gesture(&mut self, gesture: Option<PaneGesture>, area: egui::Rect) {
        let Some(gesture) = gesture else {
            return;
        };
        match gesture {
            PaneGesture::DividerDoubleClick => self.right_collapsed = true,
            PaneGesture::DividerDragStart => self.drag = DragState::Divider,
            PaneGesture::DividerDrag(pointer_x) => {
                self.drag = DragState::Divider;
                self.drag_pane(pointer_x, area, DragState::Divider);
            }
            PaneGesture::DividerDragEnd => {
                self.drag = DragState::None;
                self.save_settings();
            }
            PaneGesture::GripDoubleClick => self.right_collapsed = false,
            PaneGesture::GripDragStart => self.drag = DragState::Grip,
            PaneGesture::GripDrag(pointer_x) => {
                self.drag = DragState::Grip;
                self.drag_pane(pointer_x, area, DragState::Grip);
            }
            PaneGesture::GripDragEnd => {
                self.drag = DragState::None;
                self.save_settings();
            }
        }
    }

    /// One drag rule for both grips; only the divider has an edge collapse zone.
    fn drag_pane(&mut self, pointer_x: f32, area: egui::Rect, grip: DragState) {
        let candidate = pointer_x - area.left();
        let max_left = area.width() - MIN_PANE_WIDTH;
        if max_left < MIN_PANE_WIDTH || candidate >= max_left - grip.collapse_zone() {
            // Collapsing keeps the last valid width for a later restore.
            self.right_collapsed = true;
            return;
        }
        self.right_collapsed = false;
        let left = candidate.clamp(MIN_PANE_WIDTH, max_left);
        self.settings.left_pane_percent = layout::percent_from_width(area.width(), left);
    }
}

fn next_metadata(current: rappel_core::LeftPaneMetadata) -> rappel_core::LeftPaneMetadata {
    use rappel_core::LeftPaneMetadata::{Age, Both, CharCount, None};
    match current {
        None => Age,
        Age => CharCount,
        CharCount => Both,
        Both => None,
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
        for command in input::classify(ctx, &mut self.keyboard, has_highlight) {
            if let KeyCommand::Action(action) = command {
                self.apply_action(ctx, action);
            }
        }

        let focus = self.keyboard.focus();
        if self.applied_focus != Some(focus) {
            let id = match focus {
                Focus::Filter => self.filter_id,
                Focus::Gear => self.gear_id,
            };
            ctx.memory_mut(|memory| memory.request_focus(id));
            self.applied_focus = Some(focus);
        }

        let snapshot = self.highlight_snapshot();
        if snapshot != self.previous_highlight {
            self.scroll_left = true;
            self.scroll_right_top = true;
            self.previous_highlight = snapshot;
        }
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let now = self.now();
        let mut events = Vec::new();
        let mut gesture: Option<PaneGesture> = None;
        let mut area = egui::Rect::ZERO;

        egui::CentralPanel::default_margins().show(ui, |ui| {
            StripBuilder::new(ui)
                .size(Size::exact(FILTER_ROW_HEIGHT))
                .size(Size::remainder())
                .vertical(|mut strip| {
                    strip.cell(|ui| {
                        view::filter_row(ui, &mut self.query, self.filter_id, self.gear_id)
                    });
                    strip.cell(|ui| {
                        area = ui.available_rect_before_wrap();
                        let layout = layout::pane_layout(
                            area.width(),
                            self.settings.left_pane_percent,
                            self.right_collapsed,
                        );
                        ui.spacing_mut().item_spacing.x = 0.0;
                        let mut builder = StripBuilder::new(ui).size(Size::exact(layout.left));
                        if layout.right_visible {
                            builder = builder.size(Size::exact(layout.right));
                        }
                        builder.horizontal(|mut strip| {
                            strip.cell(|ui| {
                                events.extend(view::left_pane(
                                    ui,
                                    &self.filter,
                                    &self.history,
                                    now,
                                    LeftPaneView {
                                        metadata: self.settings.left_pane_metadata,
                                        show_right_pill: !layout.right_visible,
                                        right_visible: layout.right_visible,
                                        scroll_to_highlight: self.scroll_left,
                                    },
                                ));
                            });
                            if layout.right_visible {
                                strip.cell(|ui| {
                                    events.extend(view::right_pane(
                                        ui,
                                        &self.filter,
                                        &self.history,
                                        now,
                                        self.scroll_right_top,
                                    ));
                                });
                            }
                        });
                        gesture = view::pane_grip(ui, area, layout, self.drag);
                    });
                });
        });

        for event in events {
            self.handle_pane_event(ui.ctx(), event, area);
        }
        self.handle_gesture(gesture, area);
        self.scroll_left = false;
        self.scroll_right_top = false;
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use rappel_core::{Capture, ClipboardWrite};

    use eframe::egui::{Rect, pos2, vec2};
    use rappel_core::LeftPaneMetadata;

    use super::{DragState, RecencyTime, Settings, UiShell, next_metadata};

    #[test]
    fn selection_stages_one_guarded_write_and_promotes_once() {
        let mut history = rappel_core::History::new();
        history.capture(Capture::new(
            "alpha",
            RecencyTime::new(Duration::from_secs(1)),
        ));
        history.capture(Capture::new(
            "beta",
            RecencyTime::new(Duration::from_secs(2)),
        ));
        let mut shell = UiShell::new(history, Settings::default());
        shell.filter.set_highlight(0);

        assert!(shell.commit_highlighted());
        let write = shell
            .take_pending_write()
            .expect("selection stages a write");
        assert_eq!(write.text, "beta");
        assert_eq!(write.kind, ClipboardWrite::Guarded);
        assert_eq!(shell.history().entries()[0].text(), "beta");
        assert_eq!(shell.history().len(), 2);
        assert!(shell.take_pending_write().is_none());
    }

    #[test]
    fn selection_is_inert_without_a_highlight() {
        let mut shell = UiShell::new(rappel_core::History::new(), Settings::default());
        assert!(!shell.commit_highlighted());
        assert!(shell.take_pending_write().is_none());
    }

    fn window_area() -> Rect {
        Rect::from_min_size(pos2(0.0, 0.0), vec2(800.0, 600.0))
    }

    #[test]
    fn dragging_into_the_edge_zone_collapses_without_storing_that_width() {
        let mut shell = UiShell::new(rappel_core::History::new(), Settings::default());
        shell.drag_pane(780.0, window_area(), DragState::Divider);
        assert!(shell.right_collapsed);
        assert_eq!(shell.settings().left_pane_percent, 34);
    }

    #[test]
    fn dragging_left_restores_and_stores_the_new_width() {
        let mut shell = UiShell::new(rappel_core::History::new(), Settings::default());
        shell.right_collapsed = true;
        shell.drag_pane(400.0, window_area(), DragState::Grip);
        assert!(!shell.right_collapsed);
        assert_eq!(shell.settings().left_pane_percent, 50);
    }

    #[test]
    fn a_drag_never_stores_a_width_below_the_pane_minimum() {
        let mut shell = UiShell::new(rappel_core::History::new(), Settings::default());
        shell.drag_pane(100.0, window_area(), DragState::Grip);
        assert_eq!(shell.settings().left_pane_percent, 20);
    }

    #[test]
    fn the_pill_switches_between_collapse_and_the_remembered_width() {
        let mut shell = UiShell::new(rappel_core::History::new(), Settings::default());
        let area = window_area();
        shell.toggle_right_pane(area);
        assert!(shell.right_collapsed);
        shell.toggle_right_pane(area);
        assert!(!shell.right_collapsed);
        assert_eq!(shell.settings().left_pane_percent, 34);
    }

    #[test]
    fn metadata_pill_cycles_through_all_four_states() {
        assert_eq!(next_metadata(LeftPaneMetadata::None), LeftPaneMetadata::Age);
        assert_eq!(
            next_metadata(LeftPaneMetadata::Age),
            LeftPaneMetadata::CharCount
        );
        assert_eq!(
            next_metadata(LeftPaneMetadata::CharCount),
            LeftPaneMetadata::Both
        );
        assert_eq!(
            next_metadata(LeftPaneMetadata::Both),
            LeftPaneMetadata::None
        );
    }

    #[test]
    fn drag_state_tracks_which_grip_is_active() {
        let mut shell = UiShell::new(rappel_core::History::new(), Settings::default());
        shell.handle_gesture(Some(super::PaneGesture::DividerDragStart), window_area());
        assert_eq!(shell.drag, DragState::Divider);
        shell.handle_gesture(Some(super::PaneGesture::DividerDragEnd), window_area());
        assert_eq!(shell.drag, DragState::None);
    }
}
