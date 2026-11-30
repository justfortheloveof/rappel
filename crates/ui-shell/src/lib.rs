//! Adapter boundary for the egui user interface.
//!
//! Widgets translate egui events and core state; all policy stays in
//! `rappel-core`. The shell owns no clipboard or keybind handles.

mod format;
mod input;
mod layout;
mod settings_form;
mod settings_view;
mod view;
mod window_size;

use std::time::Instant;

use eframe::egui;
use egui_extras::{Size, StripBuilder};
use rappel_core::{
    AppAction, Capture, ClipboardWrite, EntryId, Focus, KeyCommand, Keybind, KeybindChange,
    KeybindRegistration, Keyboard, Picker, RecencyTime, SettingChange, Settings, SettingsEffects,
    SettingsKeeper, WindowSize,
};

use crate::layout::MIN_PANE_WIDTH;
use crate::settings_form::SettingsForm;
use crate::settings_view::{CaptureOutcome, SettingsEvent, SettingsView, take_capture_key};
use crate::view::{LeftPaneView, PANE_INSET, PaneEvent, PaneGesture};
use crate::window_size::WindowSizeWatch;

const ACCENT: egui::Color32 = egui::Color32::from_rgb(0x78, 0x50, 0xef);
// Chips are the match green composited over the panel at a low alpha.
const fn match_chip(alpha: u8) -> egui::Color32 {
    egui::Color32::from_rgba_unmultiplied_const(0x50, 0xef, 0x78, alpha)
}
const MATCH_INK: egui::Color32 = egui::Color32::from_rgb(0x50, 0xef, 0x78);
const MATCH_CHIP: egui::Color32 = match_chip(41);
// A matched hint is a dash, so it keeps the hue at a weaker token.
const MATCH_HINT_INK: egui::Color32 = egui::Color32::from_rgb(0x30, 0x8f, 0x48);
const MATCH_HINT_CHIP: egui::Color32 = match_chip(20);
// Layout-job chip padding, in points, on every side of the glyph bounds.
const MATCH_CHIP_EXPANSION: f32 = 3.0;
const FILTER_ROW_HEIGHT: f32 = 36.0;
const GEAR_SIZE: f32 = 22.0;
// U+EB51 (nf-cod-settings_gear) is supplied by the bundled Regular face.
const GEAR_GLYPH: &str = "\u{EB51}";
const GEAR_FONT_SIZE: f32 = 18.0;
// In that face the glyph has advance 600/1000 em and ink bbox -5…844, so its
// ink centre sits ((844 - 5) / 2 - 600 / 2) / 1000 × 18 px ≈ 2.15 px right of
// the advance centre that Align2::CENTER_CENTER uses. Paint that much left.
const GEAR_X_OFFSET: f32 = 2.15;

/// Named family holding the bundled ExtraBold face used for matched characters.
pub const BOLD_FONT_NAME: &str = "rappel-bold";

/// Installs the bundled JetBrains Mono NL Nerd Font faces as the only fonts:
/// Regular for proportional and monospace text, and ExtraBold under the named
/// family used for matched characters. egui 0.37 has no font-weight field, so
/// `RichText::strong()` only changes colour and bold needs a separate face.
pub fn install_fonts(ctx: &egui::Context) {
    let regular = "JetBrainsMonoNLNerdFont-Regular";
    let extra_bold = "JetBrainsMonoNLNerdFont-ExtraBold";

    let mut fonts = egui::FontDefinitions::empty();
    fonts.font_data.insert(
        regular.to_owned(),
        std::sync::Arc::new(egui::FontData::from_static(include_bytes!(
            "../assets/JetBrainsMonoNLNerdFont-Regular.ttf"
        ))),
    );
    fonts.font_data.insert(
        extra_bold.to_owned(),
        std::sync::Arc::new(egui::FontData::from_static(include_bytes!(
            "../assets/JetBrainsMonoNLNerdFont-ExtraBold.ttf"
        ))),
    );
    fonts
        .families
        .insert(egui::FontFamily::Proportional, vec![regular.to_owned()]);
    fonts
        .families
        .insert(egui::FontFamily::Monospace, vec![regular.to_owned()]);
    fonts.families.insert(
        egui::FontFamily::Name(BOLD_FONT_NAME.into()),
        vec![extra_bold.to_owned()],
    );
    ctx.set_fonts(fonts);
}

/// A write the later OS adapter must perform, with the core's guard policy.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PendingWrite {
    pub text: String,
    pub recency: RecencyTime,
    pub kind: ClipboardWrite,
}

/// Which whole-window view is currently on screen.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
enum Screen {
    #[default]
    Normal,
    Settings,
}

/// Which grip is being dragged, so it can stay visually active.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(crate) enum DragState {
    #[default]
    None,
    Divider,
    Grip,
}

/// The identity of the highlight, not just its rank: a new top hit at rank 0
/// still needs both panes to reset their scroll.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
struct HighlightSnapshot {
    rank: Option<usize>,
    entry: Option<EntryId>,
}

/// Shell that renders the normal view and translates input through core policy.
pub struct UiShell {
    picker: Picker,
    keeper: SettingsKeeper,
    keyboard: Keyboard,
    query: String,
    started: Instant,
    filter_id: egui::Id,
    gear_id: egui::Id,
    applied_focus: Option<Focus>,
    window_size_watch: WindowSizeWatch,
    pending_write: Option<PendingWrite>,
    right_collapsed: bool,
    drag: DragState,
    /// The left-pane percent while a pane is dragged; saved once on release.
    dragged_left_percent: Option<u8>,
    /// Panes-cell height from the previous frame: `logic()` runs before
    /// `ui()`, so paging reads the last measurement rather than the viewport.
    cached_panes_height: Option<f32>,
    previous_highlight: HighlightSnapshot,
    scroll_left: bool,
    scroll_right_top: bool,
    screen: Screen,
    settings_form: SettingsForm,
    capturing_keybind: bool,
    pending_keybind_change: Option<KeybindChange>,
    hidden_requested: bool,
}

impl UiShell {
    /// A shell for callers without an adapter; selections start from now.
    pub fn new(keeper: SettingsKeeper) -> Self {
        Self::with_origin(keeper, Instant::now())
    }

    /// Shares one recency origin with the clipboard adapter's captures. The
    /// origin is fixed at construction so it cannot be set too late.
    pub fn with_origin(keeper: SettingsKeeper, origin: Instant) -> Self {
        let picker = Picker::new(keeper.values());
        let settings_form = SettingsForm::from_settings(keeper.values());
        Self {
            picker,
            keeper,
            keyboard: Keyboard::new(),
            query: String::new(),
            started: origin,
            filter_id: egui::Id::unique("rappel_filter"),
            gear_id: egui::Id::unique("rappel_gear"),
            applied_focus: None,
            window_size_watch: WindowSizeWatch::default(),
            pending_write: None,
            right_collapsed: false,
            drag: DragState::None,
            dragged_left_percent: None,
            cached_panes_height: None,
            previous_highlight: HighlightSnapshot::default(),
            scroll_left: false,
            scroll_right_top: false,
            screen: Screen::Normal,
            settings_form,
            capturing_keybind: false,
            pending_keybind_change: None,
            hidden_requested: false,
        }
    }

    pub fn settings(&self) -> &Settings {
        self.keeper.values()
    }

    /// Applies a Capture from the clipboard adapter through core policy, so
    /// the new entry is visible on the next frame.
    pub fn accept_capture(&mut self, capture: Capture) {
        self.picker.capture(capture);
    }

    /// The guarded write staged by Enter or a double click, for the OS adapter.
    pub fn take_pending_write(&mut self) -> Option<PendingWrite> {
        self.pending_write.take()
    }

    /// A keybind change for the OS adapter to unregister and re-register.
    pub fn take_keybind_change(&mut self) -> Option<KeybindChange> {
        self.pending_keybind_change.take()
    }

    /// Reports how registering the saved keybind went. A failure opens settings
    /// with a required, empty field while keeping the saved combo for retry.
    pub fn report_keybind_registration(&mut self, registration: KeybindRegistration) {
        self.keeper.report_registration(registration);
        if registration == KeybindRegistration::Failed {
            self.open_settings();
        }
    }

    /// The registered keybind summons the window, leaves settings and enforces
    /// limits for this opening, then restores focus to the filter.
    pub fn keybind_pressed(&mut self, ctx: &egui::Context) {
        self.close_settings();
        self.keyboard.focus_filter();
        self.applied_focus = None;
        self.picker.open_window(self.now());
        ctx.send_viewport_cmd(egui::ViewportCommand::Visible(true));
        ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
    }

    /// While the window is open the registered keybind mirrors Escape on the
    /// current screen, without going through key classification or focus.
    pub fn keybind_pressed_while_open(&mut self, ctx: &egui::Context) {
        self.handle_escape(ctx);
    }

    /// A Close action hides the window instead of ending the process: the app
    /// stays resident so the global keybind can summon it again.
    pub fn hide_window(&mut self, ctx: &egui::Context) {
        self.hidden_requested = true;
        ctx.send_viewport_cmd(egui::ViewportCommand::Visible(false));
    }

    /// One screen-sensitive route shared by the open-state keybind and Escape.
    fn handle_escape(&mut self, ctx: &egui::Context) {
        if self.capturing_keybind {
            self.cancel_capture();
        } else if self.settings_open() {
            self.close_settings();
        } else {
            self.hide_window(ctx);
        }
    }

    /// Takes the hide request raised by a Close action, if any. The composition
    /// root uses it to keep polling adapters while the window is hidden.
    pub fn take_hidden_request(&mut self) -> bool {
        std::mem::take(&mut self.hidden_requested)
    }

    fn settings_open(&self) -> bool {
        self.screen == Screen::Settings
    }

    fn open_settings(&mut self) {
        if self.settings_open() {
            return;
        }
        self.screen = Screen::Settings;
        self.capturing_keybind = false;
        self.settings_form = SettingsForm::from_settings(self.keeper.values());
    }

    /// Returns to the normal view without touching the query or highlight.
    /// A filter-mode or limit change is applied only at this boundary.
    fn close_settings(&mut self) {
        if !self.settings_open() {
            return;
        }
        self.screen = Screen::Normal;
        self.capturing_keybind = false;
        self.keyboard.focus_filter();
        self.applied_focus = None;
        let now = self.now();
        self.picker.apply_settings(self.keeper.values(), now);
    }

    fn start_capture(&mut self) {
        if self.settings_open() {
            self.capturing_keybind = true;
        }
    }

    fn cancel_capture(&mut self) {
        self.capturing_keybind = false;
    }

    fn finish_capture(&mut self, ctx: &egui::Context, combo: impl Into<String>) {
        if !self.capturing_keybind {
            return;
        }
        self.capturing_keybind = false;
        self.apply_setting(ctx, SettingChange::Keybind(Keybind::new(combo)));
    }

    fn handle_settings_keys(&mut self, ctx: &egui::Context) {
        if self.capturing_keybind {
            match ctx.input_mut(take_capture_key) {
                CaptureOutcome::Captured(combo) => self.finish_capture(ctx, combo),
                CaptureOutcome::Cancelled => self.cancel_capture(),
                CaptureOutcome::None => {}
            }
            return;
        }
        if ctx.input_mut(|input| input.consume_key(egui::Modifiers::NONE, egui::Key::Escape)) {
            self.handle_escape(ctx);
        }
    }

    fn handle_settings_event(&mut self, ctx: &egui::Context, event: SettingsEvent) {
        match event {
            SettingsEvent::Done => self.close_settings(),
            SettingsEvent::RestoreDefaults => self.restore_defaults(ctx),
            SettingsEvent::Number(field) => {
                if let Some(change) = self.settings_form.change(field) {
                    self.apply_setting(ctx, change);
                }
            }
            SettingsEvent::Metadata(metadata) => {
                self.apply_setting(ctx, SettingChange::Metadata(metadata));
            }
            SettingsEvent::RightPane(visible) => self.set_right_pane_visible(ctx, visible),
            SettingsEvent::FilterMode(mode) => {
                self.apply_setting(ctx, SettingChange::FilterMode(mode));
            }
            SettingsEvent::WhiteSpaceHints(hints) => {
                self.apply_setting(ctx, SettingChange::WhiteSpaceHints(hints));
            }
            SettingsEvent::StartCapture => self.start_capture(),
        }
    }

    /// Toggles the live filter and persists the mode it ends up in, so the
    /// settings pills show the active mode and cannot undo it on close.
    fn toggle_filter_mode(&mut self, ctx: &egui::Context) {
        let mode = self.picker.toggle_mode();
        self.apply_setting(ctx, SettingChange::FilterMode(mode));
    }

    fn set_right_pane_visible(&mut self, ctx: &egui::Context, visible: bool) {
        let area = self.settings_area();
        if layout::pane_layout(area.width(), self.left_pane_percent(), self.right_collapsed)
            .right_visible
            == visible
        {
            return;
        }
        self.toggle_right_pane(ctx, area);
    }

    fn restore_defaults(&mut self, ctx: &egui::Context) {
        let effects = self.keeper.restore_defaults();
        self.carry_out(ctx, effects);
        self.right_collapsed = false;
        self.capturing_keybind = false;
        self.settings_form = SettingsForm::from_settings(self.keeper.values());
    }

    /// An invalid change is dropped: the form only offers in-range values.
    fn apply_setting(&mut self, ctx: &egui::Context, change: SettingChange) {
        if let Ok(effects) = self.keeper.apply(change) {
            self.carry_out(ctx, effects);
        }
    }

    fn carry_out(&mut self, ctx: &egui::Context, effects: SettingsEffects) {
        if let Some(size) = effects.resize {
            self.settings_form.commit_window_size(size);
            self.resize_window(ctx, size);
        }
        if let Some(change) = effects.rebind {
            self.pending_keybind_change = Some(change);
        }
        if let Some(error) = effects.save_error {
            tracing::error!("could not persist settings: {error}");
        }
    }

    fn resize_window(&mut self, ctx: &egui::Context, size: WindowSize) {
        self.window_size_watch.expect(size);
        ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(egui::vec2(
            size.width as f32,
            size.height as f32,
        )));
    }

    fn settings_area(&self) -> egui::Rect {
        let settings = self.keeper.values();
        egui::Rect::from_min_size(
            egui::pos2(0.0, 0.0),
            egui::vec2(settings.window_width as f32, settings.window_height as f32),
        )
    }

    /// The left-pane percent on screen: the dragged one while a drag lasts.
    fn left_pane_percent(&self) -> u8 {
        self.dragged_left_percent
            .unwrap_or(self.keeper.values().left_pane_percent)
    }

    fn now(&self) -> RecencyTime {
        RecencyTime::new(self.started.elapsed())
    }

    /// Re-runs the core filter when the field's text changed.
    fn sync_query(&mut self) {
        self.picker.set_query(&self.query);
    }

    /// Records a user resize in the settings; no separate window state.
    fn sync_window_size(&mut self, ctx: &egui::Context) {
        let native = ctx.input(|input| input.viewport().inner_rect);
        let viewport = ctx.viewport_rect().size();
        let Some(size) = self
            .window_size_watch
            .observe(native.map(|rect| rect.size().into()), viewport.into())
        else {
            return;
        };

        let resized = SettingChange::WindowResized {
            width: size.width,
            height: size.height,
        };
        if let Ok(SettingsEffects {
            save_error: Some(error),
            ..
        }) = self.keeper.apply(resized)
        {
            tracing::error!("could not persist window size: {error}");
        }
    }

    /// Visible left-pane rows, used as the core's paging step.
    fn page_size(&self, ctx: &egui::Context) -> usize {
        let row_height = ctx.style_of(ctx.theme()).spacing.interact_size.y.max(1.0);
        let Some(panes_height) = self.cached_panes_height else {
            return 1;
        };
        // Two fixed bands: the top inset and the reserved bottom inset.
        let available = panes_height - 2.0 * PANE_INSET;
        ((available / row_height).floor() as usize).max(1)
    }

    fn apply_action(&mut self, ctx: &egui::Context, action: AppAction) {
        match action {
            AppAction::MoveHighlight(navigation) => {
                let page_size = self.page_size(ctx);
                self.picker.move_highlight(navigation, page_size);
            }
            AppAction::ToggleFilterMode => self.toggle_filter_mode(ctx),
            AppAction::Select => self.select_and_close(ctx),
            AppAction::Close => self.hide_window(ctx),
            AppAction::OpenSettings => self.open_settings(),
            // Focus is already moved by the core classifier and applied below.
            _ => {}
        }
    }

    /// Commits the highlighted entry and closes the window on success.
    fn select_and_close(&mut self, ctx: &egui::Context) {
        if self.commit_highlighted() {
            self.hide_window(ctx);
        }
    }

    /// The one Selection path for Enter and double click.
    fn commit_highlighted(&mut self) -> bool {
        let Some(promotion) = self.picker.select(self.now()) else {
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
            rank: self.picker.highlight(),
            entry: self.picker.highlighted().map(|result| result.id()),
        }
    }

    fn handle_pane_event(&mut self, ctx: &egui::Context, event: PaneEvent) {
        match event {
            PaneEvent::EntryClicked(rank) => self.picker.highlight_rank(rank),
            PaneEvent::EntryDoubleClicked(rank) => {
                self.picker.highlight_rank(rank);
                self.select_and_close(ctx);
            }
        }
    }

    fn toggle_right_pane(&mut self, ctx: &egui::Context, area: egui::Rect) {
        let left_percent = self.left_pane_percent();
        let visible =
            layout::pane_layout(area.width(), left_percent, self.right_collapsed).right_visible;
        if visible {
            self.right_collapsed = true;
            return;
        }
        self.right_collapsed = false;
        let max_left_percent =
            layout::percent_from_width((area.width() - MIN_PANE_WIDTH).max(0.0), area.width());
        if left_percent > max_left_percent {
            self.apply_setting(ctx, SettingChange::LeftPanePercent(max_left_percent));
        }
    }

    fn handle_gesture(
        &mut self,
        ctx: &egui::Context,
        gesture: Option<PaneGesture>,
        area: egui::Rect,
    ) {
        let Some(gesture) = gesture else {
            return;
        };
        match gesture {
            PaneGesture::DividerDoubleClick => self.right_collapsed = true,
            PaneGesture::DividerDragStart => self.drag = DragState::Divider,
            PaneGesture::DividerDrag(pointer_x) => {
                self.drag = DragState::Divider;
                self.drag_pane(pointer_x, area);
            }
            PaneGesture::GripDoubleClick => self.right_collapsed = false,
            PaneGesture::GripDragStart => self.drag = DragState::Grip,
            PaneGesture::GripDrag(pointer_x) => {
                self.drag = DragState::Grip;
                self.drag_pane(pointer_x, area);
            }
            PaneGesture::DividerDragEnd | PaneGesture::GripDragEnd => self.end_drag(ctx),
        }
    }

    fn drag_pane(&mut self, pointer_x: f32, area: egui::Rect) {
        let candidate = pointer_x - area.left();
        let max_left = area.width() - MIN_PANE_WIDTH;
        if max_left < MIN_PANE_WIDTH {
            self.right_collapsed = true;
            return;
        }
        self.right_collapsed = false;
        let left = candidate.clamp(MIN_PANE_WIDTH, max_left);
        self.dragged_left_percent = Some(layout::percent_from_width(area.width(), left));
    }

    fn end_drag(&mut self, ctx: &egui::Context) {
        self.drag = DragState::None;
        if let Some(percent) = self.dragged_left_percent.take() {
            self.apply_setting(ctx, SettingChange::LeftPanePercent(percent));
        }
    }
}

impl eframe::App for UiShell {
    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.sync_query();
        if self.settings_open() {
            self.handle_settings_keys(ctx);
        } else {
            self.sync_window_size(ctx);

            let has_highlight = self.picker.highlight().is_some();
            for command in input::classify(ctx, &mut self.keyboard, has_highlight) {
                if let KeyCommand::Action(action) = command {
                    self.apply_action(ctx, action);
                }
            }

            // The filter is the only widget holding egui focus on this screen.
            // Its event filter swallows raw Tab, so native navigation never
            // arms and the core focus state drives the gear ring on its own.
            let focus = self.keyboard.focus();
            if focus == Focus::Filter && self.applied_focus != Some(focus) {
                ctx.memory_mut(|memory| memory.request_focus(self.filter_id));
                self.applied_focus = Some(focus);
            }
        }

        let snapshot = self.highlight_snapshot();
        if snapshot != self.previous_highlight {
            self.scroll_left = true;
            self.scroll_right_top = true;
            self.previous_highlight = snapshot;
        }
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        if self.settings_open() {
            let area = self.settings_area();
            let right_visible =
                layout::pane_layout(area.width(), self.left_pane_percent(), self.right_collapsed)
                    .right_visible;
            let response = egui::CentralPanel::default()
                .frame(
                    egui::Frame::new()
                        .inner_margin(8.0)
                        .fill(ui.visuals().panel_fill),
                )
                .show(ui, |ui| {
                    settings_view::show(
                        ui,
                        SettingsView {
                            form: &mut self.settings_form,
                            settings: self.keeper.values(),
                            keybind_field: self.keeper.keybind_field(),
                            capturing: self.capturing_keybind,
                            right_visible,
                        },
                    )
                });
            for event in response.inner {
                self.handle_settings_event(ui.ctx(), event);
            }
            self.scroll_left = false;
            self.scroll_right_top = false;
            return;
        }

        let now = self.now();
        let left_percent = self.left_pane_percent();
        let mut events = Vec::new();
        let mut gesture: Option<PaneGesture> = None;
        let mut gear_clicked = false;
        let mut area = egui::Rect::ZERO;

        egui::CentralPanel::default_margins().show(ui, |ui| {
            StripBuilder::new(ui)
                .size(Size::exact(FILTER_ROW_HEIGHT))
                .size(Size::remainder())
                .vertical(|mut strip| {
                    strip.cell(|ui| {
                        gear_clicked = view::filter_row(
                            ui,
                            &mut self.query,
                            self.picker.mode(),
                            self.filter_id,
                            self.gear_id,
                            self.keyboard.focus(),
                        );
                    });
                    strip.cell(|ui| {
                        area = ui.available_rect_before_wrap();
                        self.cached_panes_height = Some(area.height());
                        let layout =
                            layout::pane_layout(area.width(), left_percent, self.right_collapsed);
                        ui.spacing_mut().item_spacing.x = 0.0;
                        let mut builder = StripBuilder::new(ui).size(Size::exact(layout.left));
                        if layout.right_visible {
                            builder = builder.size(Size::exact(layout.right));
                        }
                        builder.horizontal(|mut strip| {
                            strip.cell(|ui| {
                                events.extend(view::left_pane(
                                    ui,
                                    &self.picker,
                                    now,
                                    LeftPaneView {
                                        metadata: self.keeper.values().left_pane_metadata,
                                        white_space_hints: self.keeper.values().white_space_hints,
                                        scroll_to_highlight: self.scroll_left,
                                    },
                                ));
                            });
                            if layout.right_visible {
                                strip.cell(|ui| {
                                    view::right_pane(
                                        ui,
                                        &self.picker,
                                        now,
                                        self.keeper.values().white_space_hints,
                                        self.scroll_right_top,
                                    );
                                });
                            }
                        });
                        gesture = view::pane_grip(ui, area, layout, self.drag);
                    });
                });
        });

        for event in events {
            self.handle_pane_event(ui.ctx(), event);
        }
        self.handle_gesture(ui.ctx(), gesture, area);
        if gear_clicked {
            self.open_settings();
        }
        self.scroll_left = false;
        self.scroll_right_top = false;
    }
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use rappel_core::{Capture, ClipboardWrite};

    use eframe::egui::{Rect, pos2, vec2};
    use rappel_core::{
        AppAction, FilterMode, Focus, Keybind, KeybindChange, KeybindRegistration, SettingsKeeper,
    };

    use super::settings_form::NumberField;
    use super::settings_view::SettingsEvent;
    use super::{DragState, PaneGesture, RecencyTime, Settings, UiShell};

    #[test]
    fn selection_stages_one_guarded_write_and_promotes_once() {
        let mut shell = shell_with_two_entries();
        shell.picker.highlight_rank(0);

        assert!(shell.commit_highlighted());
        let write = shell
            .take_pending_write()
            .expect("selection stages a write");
        assert_eq!(write.text, "beta");
        assert_eq!(write.kind, ClipboardWrite::Guarded);
        assert_eq!(result_texts(&shell), ["beta", "alpha"]);
        assert!(shell.take_pending_write().is_none());
    }

    #[test]
    fn selection_is_inert_without_a_highlight() {
        let mut shell = default_shell();
        assert!(!shell.commit_highlighted());
        assert!(shell.take_pending_write().is_none());
        assert!(shell.picker.highlighted().is_none());
    }

    #[test]
    fn a_capture_while_open_keeps_the_highlight_on_its_entry() {
        let mut shell = shell_with_two_entries();
        shell.picker.highlight_rank(1);

        shell.accept_capture(Capture::new(
            "gamma",
            RecencyTime::new(Duration::from_secs(3)),
        ));

        assert_eq!(shell.picker.highlight(), Some(2));
        assert_eq!(shell.picker.highlighted().unwrap().text(), "alpha");
    }

    #[test]
    fn after_a_selection_every_result_shows_its_own_entry() {
        let mut shell = shell_with_two_entries();
        shell.picker.highlight_rank(1);

        assert!(shell.commit_highlighted());

        assert_eq!(result_texts(&shell), ["alpha", "beta"]);
        for result in shell.picker.results() {
            assert_eq!(result.entry().text(), result.text());
        }
    }

    #[test]
    fn a_shared_recency_origin_dates_selections_from_that_origin() {
        let origin = Instant::now() - Duration::from_secs(10);
        let mut shell = UiShell::with_origin(SettingsKeeper::load(None), origin);
        shell.accept_capture(Capture::new(
            "alpha",
            RecencyTime::new(Duration::from_secs(1)),
        ));
        shell.accept_capture(Capture::new(
            "beta",
            RecencyTime::new(Duration::from_secs(2)),
        ));
        shell.picker.highlight_rank(0);

        assert!(shell.commit_highlighted());

        let newest = shell.picker.results().next().unwrap().entry();
        assert!(newest.recency().get() >= Duration::from_secs(10));
    }

    #[test]
    fn a_close_action_requests_a_hide_once() {
        let mut shell = default_shell();
        let ctx = eframe::egui::Context::default();
        assert!(!shell.take_hidden_request());

        shell.apply_action(&ctx, AppAction::Close);

        assert!(shell.take_hidden_request());
        assert!(!shell.take_hidden_request());
    }

    fn default_shell() -> UiShell {
        UiShell::new(SettingsKeeper::load(None))
    }

    fn window_area() -> Rect {
        Rect::from_min_size(pos2(0.0, 0.0), vec2(800.0, 600.0))
    }

    fn ctx_with_row_height(row_height: f32) -> eframe::egui::Context {
        let ctx = eframe::egui::Context::default();
        ctx.all_styles_mut(|style| style.spacing.interact_size.y = row_height);
        ctx
    }

    #[test]
    fn page_size_is_one_row_until_a_frame_caches_the_panes_height() {
        let shell = default_shell();
        assert_eq!(shell.page_size(&ctx_with_row_height(20.0)), 1);
    }

    #[test]
    fn page_size_counts_the_rows_that_fit_between_the_two_bands() {
        let mut shell = default_shell();
        shell.cached_panes_height = Some(225.0);
        assert_eq!(shell.page_size(&ctx_with_row_height(20.0)), 10);
    }

    #[test]
    fn page_size_clamps_a_short_panes_cell_to_one_row() {
        let mut shell = default_shell();
        shell.cached_panes_height = Some(35.0);
        assert_eq!(shell.page_size(&ctx_with_row_height(20.0)), 1);
        shell.cached_panes_height = Some(10.0);
        assert_eq!(shell.page_size(&ctx_with_row_height(20.0)), 1);
    }

    #[test]
    fn a_far_right_drag_clamps_to_the_pane_minimum_without_collapsing() {
        let mut shell = default_shell();
        drag_to(&mut shell, 780.0);
        assert!(!shell.right_collapsed);
        assert_eq!(shell.settings().left_pane_percent, 80);
    }

    #[test]
    fn dragging_left_restores_and_stores_the_new_width() {
        let mut shell = default_shell();
        shell.right_collapsed = true;
        drag_to(&mut shell, 400.0);
        assert!(!shell.right_collapsed);
        assert_eq!(shell.settings().left_pane_percent, 50);
    }

    #[test]
    fn a_drag_never_stores_a_width_below_the_pane_minimum() {
        let mut shell = default_shell();
        drag_to(&mut shell, 100.0);
        assert_eq!(shell.settings().left_pane_percent, 20);
    }

    /// Drags the divider to `pointer_x` and releases it, which saves the width.
    fn drag_to(shell: &mut UiShell, pointer_x: f32) {
        let ctx = eframe::egui::Context::default();
        for gesture in [
            PaneGesture::DividerDragStart,
            PaneGesture::DividerDrag(pointer_x),
            PaneGesture::DividerDragEnd,
        ] {
            shell.handle_gesture(&ctx, Some(gesture), window_area());
        }
    }

    #[test]
    fn a_drag_shows_its_width_but_saves_it_only_on_release() {
        let mut shell = default_shell();
        let ctx = eframe::egui::Context::default();
        shell.handle_gesture(&ctx, Some(PaneGesture::GripDrag(400.0)), window_area());
        assert_eq!(shell.left_pane_percent(), 50);
        assert_eq!(shell.settings().left_pane_percent, 34);

        shell.handle_gesture(&ctx, Some(PaneGesture::GripDragEnd), window_area());
        assert_eq!(shell.left_pane_percent(), 50);
        assert_eq!(shell.settings().left_pane_percent, 50);
    }

    #[test]
    fn toggling_right_pane_restores_the_remembered_width() {
        let mut shell = default_shell();
        let ctx = eframe::egui::Context::default();
        let area = window_area();
        shell.toggle_right_pane(&ctx, area);
        assert!(shell.right_collapsed);
        shell.toggle_right_pane(&ctx, area);
        assert!(!shell.right_collapsed);
        assert_eq!(shell.settings().left_pane_percent, 34);
    }

    #[test]
    fn drag_state_tracks_which_grip_is_active() {
        let mut shell = default_shell();
        let ctx = eframe::egui::Context::default();
        shell.handle_gesture(&ctx, Some(PaneGesture::DividerDragStart), window_area());
        assert_eq!(shell.drag, DragState::Divider);
        shell.handle_gesture(&ctx, Some(PaneGesture::DividerDragEnd), window_area());
        assert_eq!(shell.drag, DragState::None);
    }

    fn shell_with_two_entries() -> UiShell {
        let mut shell = default_shell();
        shell.accept_capture(Capture::new(
            "alpha",
            RecencyTime::new(Duration::from_secs(1)),
        ));
        shell.accept_capture(Capture::new(
            "beta",
            RecencyTime::new(Duration::from_secs(2)),
        ));
        shell
    }

    /// Two entries matching the query "a", plus a newer one it filters out.
    fn shell_filtered_by_a() -> UiShell {
        let mut shell = shell_with_two_entries();
        shell.accept_capture(Capture::new(
            "zed",
            RecencyTime::new(Duration::from_secs(3)),
        ));
        shell.query = "a".to_owned();
        shell.picker.set_query("a");
        shell
    }

    /// The results' Entry texts in display order: the History, newest first,
    /// under an empty query.
    fn result_texts(shell: &UiShell) -> Vec<&str> {
        shell
            .picker
            .results()
            .map(|result| result.entry().text())
            .collect()
    }

    #[test]
    fn closing_settings_restores_filter_focus_without_touching_query_or_highlight() {
        let mut shell = shell_filtered_by_a();
        shell.picker.highlight_rank(1);
        let selected = shell.picker.highlighted().unwrap().id();

        shell.open_settings();
        assert!(shell.settings_open());
        shell.close_settings();

        assert!(!shell.settings_open());
        assert_eq!(shell.query, "a");
        assert_eq!(result_texts(&shell), ["alpha", "beta"]);
        assert_eq!(shell.picker.highlight(), Some(1));
        assert_eq!(shell.picker.highlighted().unwrap().id(), selected);
        assert_eq!(shell.keyboard.focus(), Focus::Filter);
        assert_eq!(shell.applied_focus, None);
    }

    #[test]
    fn gear_action_keybind_and_done_all_leave_settings() {
        let mut shell = shell_with_two_entries();
        let ctx = eframe::egui::Context::default();
        shell.apply_action(&ctx, AppAction::OpenSettings);
        assert!(shell.settings_open());
        shell.keybind_pressed(&ctx);
        assert!(!shell.settings_open());

        shell.open_settings();
        shell.close_settings();
        assert!(!shell.settings_open());
    }

    #[test]
    fn escape_cancels_capture_without_closing_settings() {
        let mut shell = shell_with_two_entries();
        shell.open_settings();
        shell.start_capture();
        assert!(shell.capturing_keybind);

        shell.cancel_capture();

        assert!(!shell.capturing_keybind);
        assert!(shell.settings_open());
    }

    #[test]
    fn keybind_while_open_requests_a_hide_from_the_normal_view() {
        let mut shell = shell_with_two_entries();
        let ctx = eframe::egui::Context::default();
        assert!(!shell.take_hidden_request());

        shell.keybind_pressed_while_open(&ctx);

        assert!(shell.take_hidden_request());
        assert!(!shell.take_hidden_request());
        assert!(!shell.settings_open());
    }

    #[test]
    fn keybind_while_open_in_settings_leaves_settings_without_hiding() {
        let mut shell = shell_with_two_entries();
        shell.open_settings();

        shell.keybind_pressed_while_open(&eframe::egui::Context::default());

        assert!(!shell.settings_open());
        assert!(!shell.take_hidden_request());
    }

    #[test]
    fn keybind_while_open_during_capture_cancels_only_the_capture() {
        let mut shell = shell_with_two_entries();
        shell.open_settings();
        shell.start_capture();

        shell.keybind_pressed_while_open(&eframe::egui::Context::default());

        assert!(!shell.capturing_keybind);
        assert!(shell.settings_open());
        assert!(!shell.take_hidden_request());
    }

    #[test]
    fn keybind_while_open_hides_even_with_the_gear_focused() {
        let mut shell = shell_with_two_entries();
        shell.keyboard.handle(
            rappel_core::Key::Tab,
            rappel_core::Modifiers::default(),
            rappel_core::KeyContext::default(),
        );
        assert_eq!(shell.keyboard.focus(), Focus::Gear);

        shell.keybind_pressed_while_open(&eframe::egui::Context::default());

        assert!(shell.take_hidden_request());
    }

    #[test]
    fn rebinding_saves_the_combo_and_queues_it_for_the_os_adapter() {
        let mut shell = shell_with_two_entries();
        let ctx = eframe::egui::Context::default();
        shell.open_settings();
        shell.finish_capture(&ctx, "ctrl+k");
        assert!(shell.take_keybind_change().is_none());

        shell.start_capture();
        shell.finish_capture(&ctx, "ctrl+k");

        assert_eq!(shell.settings().keybind.as_str(), "ctrl+k");
        assert!(!shell.capturing_keybind);
        assert_eq!(
            shell.take_keybind_change(),
            Some(KeybindChange {
                previous: Keybind::default(),
                current: Keybind::new("ctrl+k"),
            })
        );
        assert!(shell.take_keybind_change().is_none());
    }

    #[test]
    fn a_failed_registration_requires_a_rebind_without_deleting_the_saved_combo() {
        let mut shell = shell_with_two_entries();
        shell.report_keybind_registration(KeybindRegistration::Failed);

        assert!(shell.settings_open());
        assert!(shell.keeper.keybind_field().is_required());
        assert_eq!(shell.keeper.keybind_field().displayed(), "");
        assert_eq!(shell.settings().keybind, Keybind::default());

        shell.report_keybind_registration(KeybindRegistration::Registered);
        assert!(!shell.keeper.keybind_field().is_required());
    }

    #[test]
    fn restore_defaults_resets_every_knob_and_derived_state() {
        let settings = Settings {
            max_entries: 7,
            left_pane_percent: 90,
            filter_mode: FilterMode::Substring,
            keybind: Keybind::new("ctrl+k"),
            ..Settings::default()
        };
        let mut shell = UiShell::new(SettingsKeeper::new(settings, None));
        shell.right_collapsed = true;
        shell.open_settings();
        shell.start_capture();

        shell.restore_defaults(&eframe::egui::Context::default());

        assert_eq!(shell.settings(), &Settings::default());
        assert!(!shell.right_collapsed);
        assert!(!shell.capturing_keybind);
        assert_eq!(shell.settings_form.draft(NumberField::MaxEntries), 1000.0);
        assert_eq!(
            shell.settings_form.draft(NumberField::LeftPanePercent),
            34.0
        );
        assert_eq!(
            shell.take_keybind_change().unwrap().previous.as_str(),
            "ctrl+k"
        );
    }

    #[test]
    fn an_out_of_range_number_is_neither_applied_nor_persisted() {
        let mut shell = shell_with_two_entries();
        let ctx = eframe::egui::Context::default();
        shell.open_settings();

        shell.settings_form.set_draft(NumberField::WindowWidth, 100);
        shell.handle_settings_event(&ctx, SettingsEvent::Number(NumberField::WindowWidth));
        assert_eq!(shell.settings().window_width, 800);
        assert!(
            shell
                .settings_form
                .validation_message(NumberField::WindowWidth)
                .is_some()
        );

        shell.settings_form.set_draft(NumberField::WindowWidth, 900);
        shell.handle_settings_event(&ctx, SettingsEvent::Number(NumberField::WindowWidth));
        assert_eq!(shell.settings().window_width, 900);
        assert!(
            shell
                .settings_form
                .validation_message(NumberField::WindowWidth)
                .is_none()
        );
    }

    #[test]
    fn ctrl_f_toggle_writes_the_mode_through_and_settings_close_keeps_it() {
        let mut shell = shell_filtered_by_a();
        let ctx = eframe::egui::Context::default();
        shell.picker.highlight_rank(1);
        assert_eq!(shell.picker.mode(), FilterMode::Fuzzy);
        assert_eq!(shell.settings().filter_mode, FilterMode::Fuzzy);

        shell.apply_action(&ctx, AppAction::ToggleFilterMode);

        assert_eq!(shell.picker.mode(), FilterMode::Substring);
        assert_eq!(shell.settings().filter_mode, FilterMode::Substring);
        assert_eq!(result_texts(&shell), ["beta", "alpha"]);
        assert_eq!(shell.picker.highlight(), Some(0));

        shell.open_settings();
        shell.close_settings();

        assert_eq!(shell.picker.mode(), FilterMode::Substring);
        assert_eq!(shell.settings().filter_mode, FilterMode::Substring);

        shell.apply_action(&ctx, AppAction::ToggleFilterMode);
        assert_eq!(shell.picker.mode(), FilterMode::Fuzzy);
        assert_eq!(shell.settings().filter_mode, FilterMode::Fuzzy);
    }

    #[test]
    fn changing_filter_mode_in_settings_only_refilters_on_return() {
        let mut shell = shell_filtered_by_a();
        let ctx = eframe::egui::Context::default();
        shell.picker.highlight_rank(1);

        shell.open_settings();
        shell.handle_settings_event(&ctx, SettingsEvent::FilterMode(FilterMode::Substring));

        assert_eq!(shell.settings().filter_mode, FilterMode::Substring);

        assert_eq!(shell.picker.mode(), FilterMode::Fuzzy);
        assert_eq!(shell.picker.highlight(), Some(1));

        shell.close_settings();
        assert_eq!(shell.picker.mode(), FilterMode::Substring);
        assert_eq!(result_texts(&shell), ["beta", "alpha"]);
        assert_eq!(shell.picker.highlight(), Some(0));
    }

    #[test]
    fn settings_visibility_hides_and_restores_the_remembered_width() {
        let mut shell = shell_with_two_entries();
        let ctx = eframe::egui::Context::default();
        shell.set_right_pane_visible(&ctx, false);
        assert!(shell.right_collapsed);
        assert_eq!(shell.settings().left_pane_percent, 34);

        shell.set_right_pane_visible(&ctx, true);
        assert!(!shell.right_collapsed);
        assert_eq!(shell.settings().left_pane_percent, 34);
    }

    #[test]
    fn a_tighter_entry_limit_is_enforced_when_settings_close() {
        let mut shell = shell_with_two_entries();
        shell.accept_capture(Capture::new(
            "gamma",
            RecencyTime::new(Duration::from_secs(3)),
        ));
        shell.picker.highlight_rank(1);
        let ctx = eframe::egui::Context::default();
        shell.open_settings();
        shell.settings_form.set_draft(NumberField::MaxEntries, 2);

        shell.handle_settings_event(&ctx, SettingsEvent::Number(NumberField::MaxEntries));
        assert_eq!(shell.settings().max_entries, 2);
        assert_eq!(result_texts(&shell), ["gamma", "beta", "alpha"]);
        shell.close_settings();

        assert_eq!(result_texts(&shell), ["gamma", "beta"]);
        assert_eq!(shell.picker.highlighted().unwrap().text(), "beta");
    }
}
