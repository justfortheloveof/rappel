//! Adapter boundary for the egui user interface.
//!
//! Widgets translate egui events and core state; all policy stays in
//! `rappel-core`. The shell owns no clipboard or keybind handles.

mod format;
mod input;
mod layout;
mod marked_label;
mod settings_form;
mod settings_view;
mod view;
mod visibility;
mod window_size;

use std::time::Instant;

use eframe::egui;
use egui_extras::{Size, StripBuilder};
use rappel_core::{
    AppAction, Capture, CursorMonitor, EntryId, Focus, KeyContext, Keybind, KeybindChange,
    KeybindRegistration, Keyboard, Picker, RecencyTime, SettingChange, Settings, SettingsEffects,
    SettingsKeeper, WindowSize, placement,
};

use crate::input::{CaptureOutcome, take_capture_key};
use crate::layout::{PaneSplit, RowMeasure};
use crate::settings_form::SettingsForm;
use crate::settings_view::{SettingsEvent, SettingsView};
use crate::view::{FilterRowReport, LeftPaneView, PaneEvent, PaneGesture, RightPaneView};
use crate::visibility::{Step, Visibility};
use crate::window_size::WindowSizeWatch;

const ACCENT: egui::Color32 = egui::Color32::from_rgb(0x78, 0x50, 0xef);
// Chips are the match green composited over the panel at a low alpha.
const fn match_chip(alpha: u8) -> egui::Color32 {
    egui::Color32::from_rgba_unmultiplied_const(0x50, 0xef, 0x78, alpha)
}
const MATCH_INK: egui::Color32 = egui::Color32::from_rgb(0x50, 0xef, 0x78);
const MATCH_CHIP: egui::Color32 = match_chip(41);
// Layout-job chip padding, in points, on every side of the glyph bounds.
const MATCH_CHIP_EXPANSION: f32 = 3.0;
pub(crate) const FILTER_ROW_HEIGHT: f32 = 36.0;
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

/// Half of the theme's neutral widget colour: the dormant thumb's opacity, so
/// a 2 px thumb stays visible without a hover.
const DORMANT_HANDLE_OPACITY: f32 = 0.5;

/// Installs the application's egui style: the framework's floating scroll
/// preset with exactly one field changed, the dormant thumb raised to 50% of
/// the theme's neutral widget colour so an overflowing pane shows its 2 px
/// thumb without a hover. Everything else stays the preset's: no track, the
/// 10 px bar and its halo on hover, full opacity while dragged, and zero
/// allocated width so the bar floats over the content.
pub fn install_style(ctx: &egui::Context) {
    // One pass over both theme styles: the scroll bar is theme-independent.
    ctx.all_styles_mut(|style| {
        style.spacing.scroll = egui::style::ScrollStyle::floating();
        style.spacing.scroll.dormant_handle_opacity = DORMANT_HANDLE_OPACITY;
    });
}

/// The longest a press is held and still counted as a click, in seconds. The
/// framework's 0.8 s default rejects a hesitant gear click — press held well
/// over a second, then released — so the gear never opens settings.
const MAX_CLICK_DURATION_SECONDS: f64 = 2.0;

/// Installs the application's egui input options: the click-duration limit
/// raised from the framework default, so a click held for over a second still
/// counts. The click-distance limit stays at the framework default: raising it
/// would delay the pane divider's drag decision.
pub fn install_input_options(ctx: &egui::Context) {
    ctx.options_mut(|options| {
        options.input_options.max_click_duration = MAX_CLICK_DURATION_SECONDS;
    });
}

/// The input a frame carries, judged against the visibility the frame started
/// with.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct FrameEvents {
    /// The plain text of the captures queued since the last frame.
    pub captures: Vec<String>,
    /// The registered keybind was pressed.
    pub keybind_pressed: bool,
    /// The window lost focus, for example on an Alt-Tab.
    pub focus_lost: bool,
    /// The active workspace changed, raised by the shell's workspace watcher
    /// on the compositor's workspace events; the watcher module documents why
    /// this input exists. A shown window hides on it, and an explicit intent
    /// in the same frame — a keybind or a tray click — summons instead.
    /// Platforms without a workspace watcher leave it false.
    pub workspace_changed: bool,
    /// The hidden window became visible on the compositor, for example the
    /// user exposed it by focusing it or toggling the special workspace. A
    /// correction of `shown`, not a step: the window is already there, so no
    /// visibility command is sent. Platforms without an exposure watcher
    /// leave it false.
    pub window_exposed: bool,
    /// The shown window ceased to be visible on the compositor, the mirror of
    /// `window_exposed`. A correction of `shown`, not a step. Platforms
    /// without a concealment watcher leave it false.
    pub window_concealed: bool,
    /// The tray icon was left-clicked.
    pub tray_clicked: bool,
    /// The tray menu's Quit item was chosen.
    pub quit_requested: bool,
    /// The monitor under the cursor, read on Windows each frame.
    pub cursor_monitor: Option<CursorMonitor>,
}

/// The net visibility the executed steps left for the OS adapter: the last
/// step that ran wins, so a frame that both summons and hides leaves `Hide`.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum VisibilityCommand {
    /// Show the window and focus it.
    Summon,
    /// Hide the window.
    Hide,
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
    window_size_watch: WindowSizeWatch,
    pending_write: Option<String>,
    pending_visibility: Option<VisibilityCommand>,
    pane_split: PaneSplit,
    /// The left pane's rows as the last frame that drew one measured them:
    /// `logic()` runs before `ui()`, so paging reads the previous frame.
    row_measure: Option<RowMeasure>,
    previous_highlight: HighlightSnapshot,
    scroll_left: bool,
    scroll_right_top: bool,
    screen: Screen,
    settings_form: SettingsForm,
    capturing_keybind: bool,
    pending_keybind_change: Option<KeybindChange>,
    /// The first frame still needs the one-shot summon that places the
    /// window before its first painted frame.
    first_frame: bool,
    visibility: Visibility,
}

/// Centers the outer frame in the cursor monitor's work area before the
/// window is shown. A minimized window reports no outer rect, so there is
/// nothing to place and the summon shows it where it last sat.
fn place_on_cursor_monitor(ctx: &egui::Context, cursor_monitor: CursorMonitor) {
    let Some(outer_rect) = ctx.input(|input| input.viewport().outer_rect) else {
        return;
    };
    let size = rappel_core::Size {
        width: outer_rect.width() as f64 * cursor_monitor.scale_factor,
        height: outer_rect.height() as f64 * cursor_monitor.scale_factor,
    };
    let top_left = placement(cursor_monitor.work_area, size);
    // The backend multiplies by this same factor, so the division cancels
    // and the OS receives the absolute physical-pixel target.
    let pixels_per_point = ctx.pixels_per_point() as f64;
    ctx.send_viewport_cmd(egui::ViewportCommand::OuterPosition(egui::pos2(
        (top_left.x / pixels_per_point) as f32,
        (top_left.y / pixels_per_point) as f32,
    )));
}

impl UiShell {
    /// The clock starts at construction and stamps both captures and selections.
    pub fn new(keeper: SettingsKeeper) -> Self {
        let picker = Picker::new(keeper.values());
        let settings_form = SettingsForm::from_settings(keeper.values());
        Self {
            picker,
            keeper,
            keyboard: Keyboard::new(),
            query: String::new(),
            started: Instant::now(),
            filter_id: egui::Id::unique("rappel_filter"),
            gear_id: egui::Id::unique("rappel_gear"),
            window_size_watch: WindowSizeWatch::default(),
            pending_write: None,
            pending_visibility: None,
            pane_split: PaneSplit::default(),
            row_measure: None,
            previous_highlight: HighlightSnapshot::default(),
            scroll_left: false,
            scroll_right_top: false,
            screen: Screen::Normal,
            settings_form,
            capturing_keybind: false,
            pending_keybind_change: None,
            first_frame: true,
            visibility: Visibility::new(),
        }
    }

    pub fn settings(&self) -> &Settings {
        self.keeper.values()
    }

    /// The write staged by Enter or a double click, for the OS adapter.
    pub fn take_pending_write(&mut self) -> Option<String> {
        self.pending_write.take()
    }

    /// The visibility command the executed steps left, for the OS adapter.
    pub fn take_pending_visibility(&mut self) -> Option<VisibilityCommand> {
        self.pending_visibility.take()
    }

    /// A keybind change for the OS adapter to unregister and re-register.
    pub fn take_keybind_change(&mut self) -> Option<KeybindChange> {
        self.pending_keybind_change.take()
    }

    /// Reports how registering the saved keybind went. A failure opens settings
    /// with the field marked required while keeping the saved combo for retry.
    pub fn report_keybind_registration(&mut self, registration: KeybindRegistration) {
        self.keeper.report_registration(registration);
        if registration == KeybindRegistration::Failed {
            self.open_settings();
        }
    }

    /// The registered keybind summons the window, leaves settings and enforces
    /// limits for this opening, then restores focus to the filter.
    fn summon(&mut self, ctx: &egui::Context, cursor_monitor: Option<CursorMonitor>) {
        self.close_settings();
        self.keyboard.focus_filter();
        self.picker.open_window(self.now());

        if let Some(cursor_monitor) = cursor_monitor {
            place_on_cursor_monitor(ctx, cursor_monitor);
        }
        ctx.send_viewport_cmd(egui::ViewportCommand::Visible(true));
        ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
    }

    /// A Close action hides the window instead of ending the process: the app
    /// stays resident so the global keybind can summon it again.
    fn hide(&mut self, ctx: &egui::Context) {
        if self.visibility.request_hide() {
            self.hide_viewport(ctx);
        }
    }

    /// The one shell hide step, reached once per transition to hidden. It
    /// sends the single `Visible(false)` command, then closes the Picker's
    /// window and, under Always, clears the edit buffer too.
    fn hide_viewport(&mut self, ctx: &egui::Context) {
        self.pending_visibility = Some(VisibilityCommand::Hide);
        ctx.send_viewport_cmd(egui::ViewportCommand::Visible(false));
        if self.picker.clears_query_on_close() {
            // The query sync would copy the old text back into the Picker.
            self.query.clear();
        }
        self.picker.close_window();
    }

    /// A Quit ends the process the way the window's X does: a `Close` on the
    /// root viewport. A direct process exit would skip the exit path and its
    /// cleanup, so it is never sent here.
    fn quit(&mut self, ctx: &egui::Context) {
        ctx.send_viewport_cmd(egui::ViewportCommand::Close);
    }

    /// One screen-sensitive route shared by the open-state keybind and Escape.
    fn handle_escape(&mut self, ctx: &egui::Context) {
        if self.capturing_keybind {
            self.cancel_capture();
        } else if self.settings_open() {
            self.close_settings();
        } else {
            self.hide(ctx);
        }
    }

    /// True while the window is hidden.
    pub fn is_hidden(&self) -> bool {
        self.visibility.is_hidden()
    }

    /// Carries out one visibility step.
    fn carry_out_step(
        &mut self,
        ctx: &egui::Context,
        step: Step,
        cursor_monitor: Option<CursorMonitor>,
    ) {
        match step {
            Step::None => {}
            Step::Summon => {
                // The one-shot first-frame placement is not a step and leaves
                // the seam empty; only an executed summon leaves a command.
                self.pending_visibility = Some(VisibilityCommand::Summon);
                self.summon(ctx, cursor_monitor);
            }
            Step::Hide => {
                // The state already moved to hidden when the steps were judged.
                self.hide_viewport(ctx);
            }
            Step::KeybindAsEscape => self.handle_escape(ctx),
        }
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

    fn finish_capture(&mut self, ctx: &egui::Context, combo: Keybind) {
        if !self.capturing_keybind {
            return;
        }
        self.capturing_keybind = false;
        self.apply_setting(ctx, SettingChange::Keybind(combo));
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

    fn handle_settings_event(
        &mut self,
        ctx: &egui::Context,
        event: SettingsEvent,
        panes_width: f32,
    ) {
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
            SettingsEvent::RightPane(visible) => {
                let percent = layout::visibility_percent(
                    visible,
                    panes_width,
                    self.keeper.values().left_pane_percent,
                    self.keeper.restore_left_pane_percent(),
                );
                self.apply_left_pane_percent(ctx, percent);
            }
            SettingsEvent::RightPaneLineNumbers(visible) => {
                self.apply_setting(ctx, SettingChange::RightPaneLineNumbers(visible));
            }
            SettingsEvent::FilterMode(mode) => {
                self.apply_setting(ctx, SettingChange::FilterMode(mode));
            }
            SettingsEvent::ClearFilterField(choice) => {
                self.apply_setting(ctx, SettingChange::ClearFilterField(choice));
                self.sync_clear_filter_field();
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

    fn restore_defaults(&mut self, ctx: &egui::Context) {
        let effects = self.keeper.restore_defaults();
        self.carry_out(ctx, effects);
        self.sync_clear_filter_field();
        self.capturing_keybind = false;
        self.settings_form = SettingsForm::from_settings(self.keeper.values());
    }

    /// The Clear Filter Field choice takes effect as soon as it is saved, while
    /// the other settings wait for settings to close.
    fn sync_clear_filter_field(&mut self) {
        self.picker
            .set_clear_filter_field(self.keeper.values().clear_filter_field);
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

    /// Fully visible left-pane rows, used as the core's paging step.
    fn page_size(&self) -> usize {
        self.row_measure.map_or(1, layout::rows_per_page)
    }

    fn apply_action(&mut self, ctx: &egui::Context, action: AppAction) {
        match action {
            AppAction::MoveHighlight(navigation) => {
                let page_size = self.page_size();
                self.picker.move_highlight(navigation, page_size);
            }
            AppAction::ToggleFilterMode => self.toggle_filter_mode(ctx),
            AppAction::Select => self.select_and_close(ctx),
            AppAction::Close => self.hide(ctx),
            AppAction::OpenSettings => self.open_settings(),
            // Focus is already moved by the core classifier and applied below.
            _ => {}
        }
    }

    /// Commits the highlighted entry and closes the window on success.
    fn select_and_close(&mut self, ctx: &egui::Context) {
        if self.commit_highlighted() {
            self.hide(ctx);
        }
    }

    /// The one Selection path for Enter and double click.
    fn commit_highlighted(&mut self) -> bool {
        let Some(promotion) = self.picker.select(self.now()) else {
            return false;
        };
        self.pending_write = Some(promotion.text);
        // The next frame's sync would copy the old text back into the query.
        self.query.clear();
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
            PaneEvent::PanePressed => {
                self.keyboard.focus_filter();
                self.collapse_filter_selection(ctx);
            }
        }
    }

    /// Collapses the query's selection to its cursor, so the label selection
    /// the press starts is the only one when egui copies at frame end.
    fn collapse_filter_selection(&self, ctx: &egui::Context) {
        if let Some(mut state) = egui::text_edit::TextEditState::load(ctx, self.filter_id) {
            state.cursor.set_char_range(None);
            state.store(ctx, self.filter_id);
        }
    }

    /// Applies the left-pane percent a pane gesture or the visibility pill
    /// asked for, and shows the stored result in the form.
    fn apply_left_pane_percent(&mut self, ctx: &egui::Context, percent: Option<u8>) {
        let Some(percent) = percent else {
            return;
        };
        self.apply_setting(ctx, SettingChange::LeftPanePercent(percent));
        self.settings_form
            .show_left_pane_percent(self.keeper.values().left_pane_percent);
    }

    fn handle_gesture(
        &mut self,
        ctx: &egui::Context,
        gesture: PaneGesture,
        panes_left: f32,
        panes_width: f32,
    ) {
        let percent = self.pane_split.gesture(
            gesture,
            panes_left,
            panes_width,
            self.keeper.values().left_pane_percent,
            self.keeper.restore_left_pane_percent(),
        );
        self.apply_left_pane_percent(ctx, percent);
    }

    /// egui surrenders filter focus on a click anywhere on the screen, so core
    /// focus on the filter is requested again on every frame egui no longer
    /// has it. The request never fires on a frame the filter already holds,
    /// where it would interrupt an in-progress IME composition.
    fn keep_filter_focused(&self, ctx: &egui::Context) {
        let has_focus = ctx.memory(|memory| memory.has_focus(self.filter_id));
        if self.keyboard.focus() == Focus::Filter && !has_focus {
            ctx.memory_mut(|memory| memory.request_focus(self.filter_id));
        }
    }
}

impl UiShell {
    /// One frame of shell logic.
    ///
    /// A quit request is consumed first: it only queues the `Close` the
    /// window's X sends, and the frame's remaining input is applied as usual
    /// before eframe acts on the command. The frame's captures are applied
    /// next, then its window events, then key routing. Captures always land
    /// before the window events: a capture in a summon frame arrives before the
    /// window opens, so the summon highlights the newest entry. On the first
    /// frame only, a one-shot summon runs after the captures and before the
    /// window events; it leaves visibility untouched, so a keybind in that
    /// frame still reads against the starting shown state. The window events
    /// are judged against the visibility the frame started with, and keys in
    /// the frame that ends hidden still route as before.
    pub fn logic(&mut self, ctx: &egui::Context, mut events: FrameEvents) {
        // `apply` consumes the events; the monitor is Copy and a summon step
        // still needs it.
        let cursor_monitor = events.cursor_monitor;
        if events.quit_requested {
            self.quit(ctx);
        }
        // Each capture is stamped with its own `now()`, so recencies stay
        // monotonic in the order the clipboard queued them.
        for text in std::mem::take(&mut events.captures) {
            self.picker.capture(Capture::new(text, self.now()));
        }
        if self.first_frame {
            self.first_frame = false;
            self.summon(ctx, cursor_monitor);
        }
        for step in self.visibility.apply(events) {
            self.carry_out_step(ctx, step, cursor_monitor);
        }
        self.sync_query();
        if self.settings_open() {
            self.handle_settings_keys(ctx);
        } else {
            self.sync_window_size(ctx);

            let context = KeyContext {
                has_highlight: self.picker.highlight().is_some(),
            };
            let routed =
                ctx.input_mut(|input| input::route(&mut input.events, &mut self.keyboard, context));
            for action in routed.actions {
                self.apply_action(ctx, action);
            }
            // A filter edit other than Copy or Cut made the query the most
            // recently selected text, so a label selection goes: the two must
            // never coexist, because egui copies a label selection at frame end
            // regardless of focus.
            if routed.clear_label_selection {
                ctx.plugin::<egui::text_selection::LabelSelectionState>()
                    .lock()
                    .clear_selection();
            }
            self.keep_filter_focused(ctx);
        }

        let snapshot = self.highlight_snapshot();
        if snapshot != self.previous_highlight {
            self.scroll_left = true;
            self.scroll_right_top = true;
            self.previous_highlight = snapshot;
        }
    }

    pub fn ui(&mut self, ui: &mut egui::Ui) {
        // The root Ui spans the window's inner area this frame.
        let panes_width = layout::panes_width(ui.max_rect().width());
        let stored_left_percent = self.keeper.values().left_pane_percent;
        if self.settings_open() {
            let right_visible = layout::pane_layout(panes_width, stored_left_percent).right_visible;
            let response = egui::CentralPanel::default()
                .frame(panel_frame(ui))
                .show(ui, |ui| {
                    settings_view::show(
                        ui,
                        SettingsView {
                            form: &mut self.settings_form,
                            settings: self.keeper.values(),
                            keybind: &self.keeper.values().keybind,
                            keybind_registration: self.keeper.keybind_registration(),
                            capturing: self.capturing_keybind,
                            right_visible,
                        },
                    )
                });
            for event in response.inner {
                self.handle_settings_event(ui.ctx(), event, panes_width);
            }
            self.scroll_left = false;
            self.scroll_right_top = false;
            return;
        }

        let now = self.now();
        let layout = self.pane_split.layout(panes_width, stored_left_percent);
        let mut events = Vec::new();
        let mut gesture: Option<PaneGesture> = None;
        let mut filter_row: Option<FilterRowReport> = None;
        let mut panes_left = 0.0;

        let panel = egui::CentralPanel::default().frame(panel_frame(ui));
        panel.show(ui, |ui| {
            StripBuilder::new(ui)
                .size(Size::exact(FILTER_ROW_HEIGHT))
                .size(Size::remainder())
                .vertical(|mut strip| {
                    strip.cell(|ui| {
                        filter_row = Some(view::filter_row(
                            ui,
                            &mut self.query,
                            self.picker.mode(),
                            self.filter_id,
                            self.gear_id,
                            self.keyboard.focus(),
                        ));
                    });
                    strip.cell(|ui| {
                        let area = ui.available_rect_before_wrap();
                        panes_left = area.left();
                        ui.spacing_mut().item_spacing.x = 0.0;
                        let mut builder = StripBuilder::new(ui).size(Size::exact(layout.left));
                        if layout.right_visible {
                            builder = builder.size(Size::exact(layout.right));
                        }
                        builder.horizontal(|mut strip| {
                            strip.cell(|ui| {
                                let (pane_events, row_measure) = view::left_pane(
                                    ui,
                                    &self.picker,
                                    now,
                                    LeftPaneView {
                                        metadata: self.keeper.values().left_pane_metadata,
                                        white_space_hints: self.keeper.values().white_space_hints,
                                        scroll_to_highlight: self.scroll_left,
                                    },
                                );
                                events.extend(pane_events);
                                self.row_measure = row_measure.or(self.row_measure);
                            });
                            if layout.right_visible {
                                strip.cell(|ui| {
                                    if let Some(event) = view::right_pane(
                                        ui,
                                        &self.picker,
                                        now,
                                        RightPaneView {
                                            white_space_hints: self
                                                .keeper
                                                .values()
                                                .white_space_hints,
                                            show_gutter: self
                                                .keeper
                                                .values()
                                                .right_pane_line_numbers,
                                            scroll_to_top: self.scroll_right_top,
                                        },
                                    ) {
                                        events.push(event);
                                    }
                                });
                            }
                        });
                        gesture = view::pane_grip(ui, area, layout, self.pane_split.drag_state());
                    });
                });
        });

        for event in events {
            self.handle_pane_event(ui.ctx(), event);
        }
        if let Some(gesture) = gesture {
            self.handle_gesture(ui.ctx(), gesture, panes_left, panes_width);
        }
        if let Some(row) = filter_row {
            if row.pressed {
                self.keyboard.focus_filter();
            }
            if row.gear_clicked {
                self.open_settings();
            }
        }
        self.scroll_left = false;
        self.scroll_right_top = false;
    }
}

/// The right content margin every scroll area keeps: the scroll bar's band
/// plus its gap, so the bar floats in reserved space and never touches the
/// content.
pub(crate) fn scroll_content_margin() -> egui::Margin {
    egui::Margin {
        right: layout::SCROLL_CONTENT_MARGIN as i8,
        ..Default::default()
    }
}

/// The frame both screens draw in, so they share one panes width.
fn panel_frame(ui: &egui::Ui) -> egui::Frame {
    egui::Frame::new()
        .inner_margin(layout::PANEL_MARGIN)
        .fill(ui.visuals().panel_fill)
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use eframe::egui::{
        Color32, Event, Modifiers, OutputCommand, PointerButton, Pos2, RawInput, Rect,
        ViewportCommand, pos2,
    };

    use rappel_core::Capture;

    use rappel_core::{
        AppAction, ClearFilterField, CursorMonitor, FilterMode, Focus, Keybind, KeybindChange,
        KeybindKey, KeybindModifiers, KeybindRegistration, LeftPaneMetadata, SettingsKeeper,
        WorkArea,
    };

    use crate::format::{HINT_GLYPH, TAB_HINT_GLYPH};

    use super::settings_form::NumberField;
    use super::settings_view::SettingsEvent;
    use super::{
        ACCENT, FrameEvents, GEAR_GLYPH, PaneEvent, PaneGesture, RecencyTime, RowMeasure, Settings,
        Step, UiShell, VisibilityCommand, install_fonts, install_input_options,
    };

    const PANES_LEFT: f32 = 16.0;
    const PANES_WIDTH: f32 = 768.0;
    const PRIMARY_WORK_AREA: WorkArea = WorkArea {
        left: 0.0,
        top: 0.0,
        right: 1920.0,
        bottom: 1032.0,
    };

    fn ctrl_k() -> Keybind {
        Keybind::new(
            KeybindModifiers {
                ctrl: true,
                ..KeybindModifiers::default()
            },
            KeybindKey::KeyK,
        )
    }

    #[test]
    fn selection_stages_one_write_and_promotes_once() {
        let mut shell = shell_with_two_entries();
        shell.picker.highlight_rank(0);

        assert!(shell.commit_highlighted());
        let write = shell
            .take_pending_write()
            .expect("selection stages a write");
        assert_eq!(write, "beta");
        assert_eq!(result_texts(&shell), ["beta", "alpha"]);
        assert!(shell.take_pending_write().is_none());
    }

    #[test]
    fn selection_is_inert_without_a_highlight() {
        let mut shell = settled_shell();
        assert!(!shell.commit_highlighted());
        assert!(shell.take_pending_write().is_none());
        assert!(shell.picker.highlighted().is_none());
    }

    #[test]
    fn a_capture_while_open_keeps_the_highlight_on_its_entry() {
        let mut shell = shell_with_two_entries();
        shell.picker.highlight_rank(1);

        shell.picker.capture(Capture::new(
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
    fn a_close_action_hides_at_once_and_a_second_close_sends_nothing() {
        let mut shell = settled_shell();
        let ctx = eframe::egui::Context::default();
        assert!(!shell.is_hidden());

        shell.apply_action(&ctx, AppAction::Close);

        assert!(shell.is_hidden());
        assert_eq!(hidden_commands(&ctx), 1);

        shell.apply_action(&ctx, AppAction::Close);

        assert_eq!(hidden_commands(&ctx), 1);
    }

    /// The queued `Visible(false)` viewport commands, for assertions.
    fn hidden_commands(ctx: &eframe::egui::Context) -> usize {
        ctx.viewport(|viewport| {
            viewport
                .commands
                .iter()
                .filter(|command| matches!(command, eframe::egui::ViewportCommand::Visible(false)))
                .count()
        })
    }

    #[test]
    fn a_double_click_selection_hides_at_once() {
        let mut shell = shell_with_two_entries();
        shell.picker.highlight_rank(0);
        let ctx = eframe::egui::Context::default();

        shell.handle_pane_event(&ctx, PaneEvent::EntryDoubleClicked(0));

        assert!(shell.is_hidden());

        // The hide reached the visibility state in the same frame, so the
        // next frame's keybind summons instead of closing again.
        shell.logic(
            &ctx,
            FrameEvents {
                keybind_pressed: true,
                ..Default::default()
            },
        );

        assert!(!shell.is_hidden());
    }

    /// Feeds one Enter press into the next `logic` pass, as the window receives it.
    fn press_enter(shell: &mut UiShell) {
        press_key(shell, eframe::egui::Key::Enter);
    }

    /// Feeds one key press into the next `logic` pass, as the window receives it.
    fn press_key(shell: &mut UiShell, key: eframe::egui::Key) {
        let ctx = eframe::egui::Context::default();
        ctx.input_mut(|input| {
            input.events.push(Event::Key {
                key,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: Modifiers::NONE,
            });
        });
        shell.logic(&ctx, FrameEvents::default());
    }

    /// Asserts that choosing `chosen` staged it, emptied the query, and left
    /// the whole History with the chosen entry first and highlighted.
    fn assert_selection_cleared_the_query(shell: &mut UiShell, chosen: &str) {
        assert_eq!(shell.take_pending_write().as_deref(), Some(chosen));
        assert_eq!(shell.query, "");
        assert_eq!(result_texts(shell), [chosen, "zed", "alpha"]);
        assert_eq!(shell.picker.highlight(), Some(0));
        assert_eq!(shell.picker.highlighted().unwrap().text(), chosen);
    }

    #[test]
    fn enter_clears_the_query_after_staging_the_chosen_entry() {
        let mut shell = shell_filtered_by_a();
        shell.picker.highlight_rank(1);

        press_enter(&mut shell);

        assert_selection_cleared_the_query(&mut shell, "beta");
    }

    #[test]
    fn a_double_click_selection_clears_the_query() {
        let mut shell = shell_filtered_by_a();
        let ctx = eframe::egui::Context::default();

        shell.handle_pane_event(&ctx, PaneEvent::EntryDoubleClicked(1));

        assert_selection_cleared_the_query(&mut shell, "beta");
    }

    #[test]
    fn enter_with_no_highlight_keeps_the_query() {
        let mut shell = shell_filtered_by_a();
        shell.query = "zzz".to_owned();

        press_enter(&mut shell);

        assert!(shell.take_pending_write().is_none());
        assert_eq!(shell.query, "zzz");
        assert!(result_texts(&shell).is_empty());
        assert_eq!(shell.picker.highlight(), None);
        assert!(!shell.is_hidden());
    }

    #[test]
    fn escape_in_the_normal_view_hides_at_once_and_a_second_escape_sends_nothing() {
        let mut shell = settled_shell();
        let ctx = eframe::egui::Context::default();

        shell.handle_escape(&ctx);

        assert!(shell.is_hidden());
        assert_eq!(hidden_commands(&ctx), 1);

        shell.handle_escape(&ctx);

        assert_eq!(hidden_commands(&ctx), 1);
    }

    #[test]
    fn a_keybind_while_the_normal_view_is_shown_hides_with_one_command() {
        let mut shell = shell_with_two_entries();
        let ctx = eframe::egui::Context::default();

        shell.logic(
            &ctx,
            FrameEvents {
                keybind_pressed: true,
                ..Default::default()
            },
        );

        assert!(shell.is_hidden());
        assert_eq!(hidden_commands(&ctx), 1);
    }

    #[test]
    fn a_focus_loss_hides_with_one_command_and_later_hides_send_nothing() {
        let mut shell = shell_with_two_entries();
        let ctx = eframe::egui::Context::default();

        shell.logic(
            &ctx,
            FrameEvents {
                focus_lost: true,
                ..Default::default()
            },
        );

        assert!(shell.is_hidden());
        assert_eq!(hidden_commands(&ctx), 1);

        shell.logic(
            &ctx,
            FrameEvents {
                focus_lost: true,
                ..Default::default()
            },
        );
        shell.apply_action(&ctx, AppAction::Close);
        shell.handle_escape(&ctx);

        assert_eq!(hidden_commands(&ctx), 1);
    }

    #[test]
    fn a_focus_loss_while_settings_is_open_hides_and_leaves_settings_open() {
        let mut shell = shell_with_two_entries();
        let ctx = eframe::egui::Context::default();
        shell.open_settings();

        shell.logic(
            &ctx,
            FrameEvents {
                focus_lost: true,
                ..Default::default()
            },
        );

        assert!(shell.is_hidden());
        assert!(shell.settings_open());
        assert_eq!(hidden_commands(&ctx), 1);
    }

    #[test]
    fn a_focus_loss_in_settings_empties_the_field_once_always_is_saved() {
        let mut shell = shell_filtered_by_a();
        let ctx = eframe::egui::Context::default();
        shell.open_settings();
        shell.handle_settings_event(
            &ctx,
            SettingsEvent::ClearFilterField(ClearFilterField::Always),
            PANES_WIDTH,
        );

        shell.logic(
            &ctx,
            FrameEvents {
                focus_lost: true,
                ..Default::default()
            },
        );

        assert!(shell.is_hidden());
        assert!(shell.settings_open());
        assert_field_cleared(&shell);
    }

    #[test]
    fn a_focus_loss_in_settings_empties_the_field_when_always_was_saved_before() {
        let mut shell = shell_filtered_by_a_under(ClearFilterField::Always);
        shell.open_settings();

        shell.logic(
            &eframe::egui::Context::default(),
            FrameEvents {
                focus_lost: true,
                ..Default::default()
            },
        );

        assert!(shell.is_hidden());
        assert!(shell.settings_open());
        assert_field_cleared(&shell);
    }

    #[test]
    fn escape_in_the_normal_view_empties_the_field_under_always() {
        let mut shell = shell_filtered_by_a_under(ClearFilterField::Always);

        press_key(&mut shell, eframe::egui::Key::Escape);

        assert!(shell.is_hidden());
        assert_field_cleared(&shell);
    }

    #[test]
    fn escape_in_the_normal_view_keeps_the_field_under_on_selection() {
        let mut shell = shell_filtered_by_a_under(ClearFilterField::OnSelection);
        shell.picker.highlight_rank(1);

        press_key(&mut shell, eframe::egui::Key::Escape);

        assert!(shell.is_hidden());
        assert_field_kept(&shell, ClearFilterField::OnSelection);
    }

    #[test]
    fn a_focus_loss_empties_the_field_under_always() {
        let mut shell = shell_filtered_by_a_under(ClearFilterField::Always);

        shell.logic(
            &eframe::egui::Context::default(),
            FrameEvents {
                focus_lost: true,
                ..Default::default()
            },
        );

        assert!(shell.is_hidden());
        assert_field_cleared(&shell);
    }

    #[test]
    fn a_focus_loss_keeps_the_field_under_on_selection() {
        let mut shell = shell_filtered_by_a_under(ClearFilterField::OnSelection);
        shell.picker.highlight_rank(1);

        shell.logic(
            &eframe::egui::Context::default(),
            FrameEvents {
                focus_lost: true,
                ..Default::default()
            },
        );

        assert!(shell.is_hidden());
        assert_field_kept(&shell, ClearFilterField::OnSelection);
    }

    #[test]
    fn a_focus_loss_in_settings_keeps_the_field_under_on_selection() {
        let mut shell = shell_filtered_by_a_under(ClearFilterField::OnSelection);
        shell.picker.highlight_rank(1);
        shell.open_settings();

        shell.logic(
            &eframe::egui::Context::default(),
            FrameEvents {
                focus_lost: true,
                ..Default::default()
            },
        );

        assert!(shell.is_hidden());
        assert!(shell.settings_open());
        assert_field_kept(&shell, ClearFilterField::OnSelection);
    }

    #[test]
    fn a_keybind_while_shown_empties_the_field_under_always() {
        let mut shell = shell_filtered_by_a_under(ClearFilterField::Always);

        shell.logic(
            &eframe::egui::Context::default(),
            FrameEvents {
                keybind_pressed: true,
                ..Default::default()
            },
        );

        assert!(shell.is_hidden());
        assert_field_cleared(&shell);
    }

    #[test]
    fn a_keybind_while_shown_keeps_the_field_under_on_selection() {
        let mut shell = shell_filtered_by_a_under(ClearFilterField::OnSelection);
        shell.picker.highlight_rank(1);

        shell.logic(
            &eframe::egui::Context::default(),
            FrameEvents {
                keybind_pressed: true,
                ..Default::default()
            },
        );

        assert!(shell.is_hidden());
        assert_field_kept(&shell, ClearFilterField::OnSelection);
    }

    #[test]
    fn a_close_action_empties_the_field_under_always() {
        let mut shell = shell_filtered_by_a_under(ClearFilterField::Always);

        shell.apply_action(&eframe::egui::Context::default(), AppAction::Close);

        assert!(shell.is_hidden());
        assert_field_cleared(&shell);
    }

    #[test]
    fn a_close_action_keeps_the_field_under_on_selection() {
        let mut shell = shell_filtered_by_a_under(ClearFilterField::OnSelection);
        shell.picker.highlight_rank(1);

        shell.apply_action(&eframe::egui::Context::default(), AppAction::Close);

        assert!(shell.is_hidden());
        assert_field_kept(&shell, ClearFilterField::OnSelection);
    }

    #[test]
    fn enter_clears_the_field_under_both_choices() {
        for choice in [ClearFilterField::Always, ClearFilterField::OnSelection] {
            let mut shell = shell_filtered_by_a_under(choice);
            shell.picker.highlight_rank(1);

            press_enter(&mut shell);

            assert_selection_cleared_the_query(&mut shell, "beta");
        }
    }

    #[test]
    fn a_double_click_selection_clears_the_field_under_both_choices() {
        for choice in [ClearFilterField::Always, ClearFilterField::OnSelection] {
            let mut shell = shell_filtered_by_a_under(choice);
            let ctx = eframe::egui::Context::default();

            shell.handle_pane_event(&ctx, PaneEvent::EntryDoubleClicked(1));

            assert_selection_cleared_the_query(&mut shell, "beta");
        }
    }

    #[test]
    fn enter_with_no_highlight_keeps_the_field_under_both_choices() {
        for choice in [ClearFilterField::Always, ClearFilterField::OnSelection] {
            let mut shell = shell_filtered_by_a_under(choice);
            shell.query = "zzz".to_owned();

            press_enter(&mut shell);

            assert!(shell.take_pending_write().is_none());
            assert_eq!(shell.query, "zzz", "{choice:?}");
            assert!(result_texts(&shell).is_empty(), "{choice:?}");
            assert_eq!(shell.picker.highlight(), None, "{choice:?}");
            assert!(!shell.is_hidden());
        }
    }

    #[test]
    fn done_in_settings_keeps_the_field_under_both_choices() {
        for choice in [ClearFilterField::Always, ClearFilterField::OnSelection] {
            let mut shell = shell_filtered_by_a_under(choice);
            shell.picker.highlight_rank(1);
            shell.open_settings();

            shell.handle_settings_event(
                &eframe::egui::Context::default(),
                SettingsEvent::Done,
                PANES_WIDTH,
            );

            assert!(!shell.settings_open());
            assert!(!shell.is_hidden());
            assert_field_kept(&shell, choice);
        }
    }

    #[test]
    fn escape_in_settings_keeps_the_field_under_both_choices() {
        for choice in [ClearFilterField::Always, ClearFilterField::OnSelection] {
            let mut shell = shell_filtered_by_a_under(choice);
            shell.picker.highlight_rank(1);
            shell.open_settings();

            press_key(&mut shell, eframe::egui::Key::Escape);

            assert!(!shell.settings_open());
            assert!(!shell.is_hidden());
            assert_field_kept(&shell, choice);
        }
    }

    #[test]
    fn a_keybind_in_settings_keeps_the_field_under_both_choices() {
        for choice in [ClearFilterField::Always, ClearFilterField::OnSelection] {
            let mut shell = shell_filtered_by_a_under(choice);
            shell.picker.highlight_rank(1);
            shell.open_settings();

            shell.logic(
                &eframe::egui::Context::default(),
                FrameEvents {
                    keybind_pressed: true,
                    ..Default::default()
                },
            );

            assert!(!shell.settings_open());
            assert!(!shell.is_hidden());
            assert_field_kept(&shell, choice);
        }
    }

    #[test]
    fn escape_on_the_gear_keeps_the_field_under_both_choices() {
        for choice in [ClearFilterField::Always, ClearFilterField::OnSelection] {
            let mut shell = shell_filtered_by_a_under(choice);
            shell.picker.highlight_rank(1);
            shell.keyboard.handle(
                rappel_core::Key::Tab,
                rappel_core::Modifiers::default(),
                rappel_core::KeyContext {
                    has_highlight: true,
                },
            );
            assert_eq!(shell.keyboard.focus(), Focus::Gear);

            press_key(&mut shell, eframe::egui::Key::Escape);

            assert_eq!(shell.keyboard.focus(), Focus::Filter);
            assert!(!shell.is_hidden());
            assert_field_kept(&shell, choice);
        }
    }

    #[test]
    fn ctrl_f_keeps_the_field_under_both_choices() {
        for choice in [ClearFilterField::Always, ClearFilterField::OnSelection] {
            let mut shell = shell_filtered_by_a_under(choice);

            shell.apply_action(
                &eframe::egui::Context::default(),
                AppAction::ToggleFilterMode,
            );

            assert_eq!(shell.query, "a", "{choice:?}");
            assert_eq!(result_texts(&shell), ["beta", "alpha"], "{choice:?}");
            assert_eq!(shell.picker.highlight(), Some(0), "{choice:?}");
        }
    }

    #[test]
    fn a_tray_click_on_a_visible_window_keeps_the_field_under_both_choices() {
        for choice in [ClearFilterField::Always, ClearFilterField::OnSelection] {
            let mut shell = shell_filtered_by_a_under(choice);

            shell.logic(
                &eframe::egui::Context::default(),
                FrameEvents {
                    tray_clicked: true,
                    ..Default::default()
                },
            );

            assert!(!shell.is_hidden());
            assert_eq!(shell.query, "a", "{choice:?}");
            assert_eq!(result_texts(&shell), ["alpha", "beta"], "{choice:?}");
            assert_eq!(shell.picker.highlight(), Some(0), "{choice:?}");
            assert_eq!(
                shell.picker.highlighted().unwrap().text(),
                "alpha",
                "{choice:?}"
            );
        }
    }

    #[test]
    fn the_first_frame_keeps_the_field_under_both_choices() {
        for choice in [ClearFilterField::Always, ClearFilterField::OnSelection] {
            let mut shell = shell_filtered_by_a_under(choice);
            shell.first_frame = true;

            shell.logic(&eframe::egui::Context::default(), FrameEvents::default());

            assert!(!shell.is_hidden());
            assert_eq!(shell.query, "a", "{choice:?}");
            assert_eq!(result_texts(&shell), ["alpha", "beta"], "{choice:?}");
            assert_eq!(shell.picker.highlight(), Some(0), "{choice:?}");
            assert_eq!(
                shell.picker.highlighted().unwrap().text(),
                "alpha",
                "{choice:?}"
            );
        }
    }

    #[test]
    fn reopening_after_a_hide_under_always_shows_an_empty_field_and_the_whole_history() {
        let mut shell = shell_filtered_by_a_under(ClearFilterField::Always);
        let ctx = eframe::egui::Context::default();
        press_key(&mut shell, eframe::egui::Key::Escape);
        assert!(shell.is_hidden());

        shell.logic(
            &ctx,
            FrameEvents {
                keybind_pressed: true,
                ..Default::default()
            },
        );

        assert!(!shell.is_hidden());
        assert_field_cleared(&shell);
    }

    #[test]
    fn reopening_after_a_hide_under_on_selection_shows_the_kept_field() {
        let mut shell = shell_filtered_by_a_under(ClearFilterField::OnSelection);
        press_key(&mut shell, eframe::egui::Key::Escape);

        shell.logic(
            &eframe::egui::Context::default(),
            FrameEvents {
                keybind_pressed: true,
                ..Default::default()
            },
        );

        assert!(!shell.is_hidden());
        assert_eq!(shell.query, "a");
        assert_eq!(result_texts(&shell), ["alpha", "beta"]);
        assert_eq!(shell.picker.highlight(), Some(0));
        assert_eq!(shell.picker.highlighted().unwrap().text(), "alpha");
    }

    #[test]
    fn restore_defaults_puts_the_on_selection_choice_into_effect_at_once() {
        let mut shell = shell_filtered_by_a_under(ClearFilterField::Always);
        let ctx = eframe::egui::Context::default();
        shell.open_settings();

        shell.restore_defaults(&ctx);
        assert_eq!(
            shell.settings().clear_filter_field,
            ClearFilterField::OnSelection
        );

        shell.logic(
            &ctx,
            FrameEvents {
                focus_lost: true,
                ..Default::default()
            },
        );

        assert!(shell.is_hidden());
        assert_eq!(shell.query, "a");
        assert_eq!(result_texts(&shell), ["alpha", "beta"]);
    }

    #[test]
    fn switching_to_on_selection_in_settings_keeps_the_field_and_highlight_on_focus_loss() {
        let mut shell = shell_filtered_by_a_under(ClearFilterField::Always);
        let ctx = eframe::egui::Context::default();
        shell.picker.highlight_rank(1);
        shell.open_settings();
        shell.handle_settings_event(
            &ctx,
            SettingsEvent::ClearFilterField(ClearFilterField::OnSelection),
            PANES_WIDTH,
        );

        shell.logic(
            &ctx,
            FrameEvents {
                focus_lost: true,
                ..Default::default()
            },
        );

        assert!(shell.is_hidden());
        assert_field_kept(&shell, ClearFilterField::OnSelection);
    }

    #[test]
    fn saving_the_clear_choice_leaves_a_pending_filter_mode_for_settings_close() {
        let mut shell = shell_filtered_by_a();
        let ctx = eframe::egui::Context::default();
        shell.open_settings();
        shell.handle_settings_event(
            &ctx,
            SettingsEvent::FilterMode(FilterMode::Substring),
            PANES_WIDTH,
        );

        shell.handle_settings_event(
            &ctx,
            SettingsEvent::ClearFilterField(ClearFilterField::Always),
            PANES_WIDTH,
        );

        assert_eq!(shell.picker.mode(), FilterMode::Fuzzy);
        assert_eq!(result_texts(&shell), ["alpha", "beta"]);

        shell.close_settings();

        assert_eq!(shell.picker.mode(), FilterMode::Substring);
    }

    #[test]
    fn captures_in_a_summon_frame_are_applied_before_the_summon() {
        let mut shell = shell_with_two_entries();
        let ctx = eframe::egui::Context::default();
        shell.apply_action(&ctx, AppAction::Close);
        assert!(shell.is_hidden());

        shell.logic(
            &ctx,
            FrameEvents {
                captures: vec!["new".into()],
                keybind_pressed: true,
                ..Default::default()
            },
        );

        assert!(!shell.is_hidden());
        assert_eq!(shell.picker.highlight(), Some(0));
        assert_eq!(shell.picker.highlighted().unwrap().text(), "new");
    }

    /// A shell taken to hidden through a Close on a separate context, so the
    /// commands queued by the summon under test stand alone.
    fn hidden_shell() -> UiShell {
        let mut shell = settled_shell();
        shell.apply_action(&eframe::egui::Context::default(), AppAction::Close);
        assert!(shell.is_hidden());
        shell
    }

    fn viewport_commands(ctx: &eframe::egui::Context) -> Vec<ViewportCommand> {
        ctx.viewport(|viewport| viewport.commands.clone())
    }

    /// Seeds the headless context's viewport info for the frame under test.
    fn seed_viewport(ctx: &eframe::egui::Context, outer_rect: Option<Rect>, pixels_per_point: f32) {
        ctx.input_mut(|input| {
            let info = input
                .raw
                .viewports
                .get_mut(&eframe::egui::ViewportId::ROOT)
                .expect("the headless root viewport");
            info.outer_rect = outer_rect;
            info.native_pixels_per_point = Some(pixels_per_point);
            input.pixels_per_point = pixels_per_point;
        });
    }

    fn cursor_monitor(work_area: WorkArea, scale_factor: f64) -> CursorMonitor {
        CursorMonitor {
            work_area,
            scale_factor,
        }
    }

    fn window_rect() -> Rect {
        Rect::from_min_size(pos2(0.0, 0.0), eframe::egui::vec2(800.0, 600.0))
    }

    fn summon_events(cursor_monitor: Option<CursorMonitor>) -> FrameEvents {
        FrameEvents {
            keybind_pressed: true,
            cursor_monitor,
            ..Default::default()
        }
    }

    #[test]
    fn a_keybind_summon_moves_the_hidden_window_before_showing_and_focusing_it() {
        let mut shell = hidden_shell();
        let ctx = eframe::egui::Context::default();
        seed_viewport(&ctx, Some(window_rect()), 1.0);

        shell.logic(
            &ctx,
            summon_events(Some(cursor_monitor(PRIMARY_WORK_AREA, 1.0))),
        );

        assert_eq!(
            viewport_commands(&ctx),
            vec![
                ViewportCommand::OuterPosition(pos2(560.0, 216.0)),
                ViewportCommand::Visible(true),
                ViewportCommand::Focus,
            ]
        );
    }

    #[test]
    fn a_summon_without_a_cursor_monitor_only_shows_and_focuses() {
        let mut shell = hidden_shell();
        let ctx = eframe::egui::Context::default();
        seed_viewport(&ctx, Some(window_rect()), 1.0);

        shell.logic(&ctx, summon_events(None));

        assert_eq!(
            viewport_commands(&ctx),
            vec![ViewportCommand::Visible(true), ViewportCommand::Focus]
        );
    }

    #[test]
    fn a_summon_without_an_outer_rect_only_shows_and_focuses() {
        let mut shell = hidden_shell();
        let ctx = eframe::egui::Context::default();
        seed_viewport(&ctx, None, 1.0);

        shell.logic(
            &ctx,
            summon_events(Some(cursor_monitor(PRIMARY_WORK_AREA, 1.0))),
        );

        assert_eq!(
            viewport_commands(&ctx),
            vec![ViewportCommand::Visible(true), ViewportCommand::Focus]
        );
    }

    #[test]
    fn a_summon_divides_the_physical_placement_by_the_window_scale() {
        let mut shell = hidden_shell();
        let ctx = eframe::egui::Context::default();
        seed_viewport(&ctx, Some(window_rect()), 1.5);

        shell.logic(
            &ctx,
            summon_events(Some(cursor_monitor(PRIMARY_WORK_AREA, 1.0))),
        );

        assert_eq!(
            viewport_commands(&ctx),
            vec![
                ViewportCommand::OuterPosition(pos2((560.0 / 1.5) as f32, 144.0)),
                ViewportCommand::Visible(true),
                ViewportCommand::Focus,
            ]
        );
    }

    #[test]
    fn a_summon_sizes_the_window_in_the_target_monitors_physical_pixels() {
        let mut shell = hidden_shell();
        let ctx = eframe::egui::Context::default();
        seed_viewport(&ctx, Some(window_rect()), 1.0);

        shell.logic(
            &ctx,
            summon_events(Some(cursor_monitor(
                WorkArea {
                    left: 1920.0,
                    top: 0.0,
                    right: 3840.0,
                    bottom: 1008.0,
                },
                1.5,
            ))),
        );

        assert_eq!(
            viewport_commands(&ctx),
            vec![
                ViewportCommand::OuterPosition(pos2(2280.0, 54.0)),
                ViewportCommand::Visible(true),
                ViewportCommand::Focus,
            ]
        );
    }

    /// A fresh shell whose first frame has not run yet, so the one-shot
    /// summon still fires on its next `logic` pass.
    fn unlaunched_shell() -> UiShell {
        UiShell::new(SettingsKeeper::load(None))
    }

    #[test]
    fn the_first_frame_places_the_window_before_showing_and_focusing_it() {
        let mut shell = unlaunched_shell();
        let ctx = eframe::egui::Context::default();
        seed_viewport(&ctx, Some(window_rect()), 1.0);

        shell.logic(
            &ctx,
            FrameEvents {
                cursor_monitor: Some(cursor_monitor(PRIMARY_WORK_AREA, 1.0)),
                ..Default::default()
            },
        );

        assert_eq!(
            viewport_commands(&ctx),
            vec![
                ViewportCommand::OuterPosition(pos2(560.0, 216.0)),
                ViewportCommand::Visible(true),
                ViewportCommand::Focus,
            ]
        );
        assert!(!shell.is_hidden());
    }

    #[test]
    fn the_first_frame_without_a_cursor_monitor_only_shows_and_focuses() {
        let mut shell = unlaunched_shell();
        let ctx = eframe::egui::Context::default();
        seed_viewport(&ctx, Some(window_rect()), 1.0);

        shell.logic(&ctx, FrameEvents::default());

        assert_eq!(
            viewport_commands(&ctx),
            vec![ViewportCommand::Visible(true), ViewportCommand::Focus]
        );
        assert!(!shell.is_hidden());
    }

    #[test]
    fn the_first_frame_with_no_outer_rect_only_shows_and_focuses() {
        let mut shell = unlaunched_shell();
        let ctx = eframe::egui::Context::default();
        seed_viewport(&ctx, None, 1.0);

        shell.logic(
            &ctx,
            FrameEvents {
                cursor_monitor: Some(cursor_monitor(PRIMARY_WORK_AREA, 1.0)),
                ..Default::default()
            },
        );

        assert_eq!(
            viewport_commands(&ctx),
            vec![ViewportCommand::Visible(true), ViewportCommand::Focus]
        );
        assert!(!shell.is_hidden());
    }

    #[test]
    fn only_the_first_frame_carries_the_position_command() {
        let mut shell = unlaunched_shell();
        let ctx = eframe::egui::Context::default();
        seed_viewport(&ctx, Some(window_rect()), 1.0);
        let events = || FrameEvents {
            cursor_monitor: Some(cursor_monitor(PRIMARY_WORK_AREA, 1.0)),
            ..Default::default()
        };

        shell.logic(&ctx, events());
        assert!(
            viewport_commands(&ctx)
                .iter()
                .any(|command| matches!(command, ViewportCommand::OuterPosition(_)))
        );

        // A fresh context keeps the second frame's commands separate from the
        // first frame's, so only the frame under test is inspected.
        let second = eframe::egui::Context::default();
        seed_viewport(&second, Some(window_rect()), 1.0);
        shell.logic(&second, events());

        assert!(
            viewport_commands(&second)
                .iter()
                .all(|command| !matches!(command, ViewportCommand::OuterPosition(_)))
        );
    }

    #[test]
    fn a_keybind_in_the_first_frame_reads_as_escape_while_shown() {
        let mut shell = unlaunched_shell();
        let ctx = eframe::egui::Context::default();
        seed_viewport(&ctx, Some(window_rect()), 1.0);

        shell.logic(
            &ctx,
            FrameEvents {
                keybind_pressed: true,
                cursor_monitor: Some(cursor_monitor(PRIMARY_WORK_AREA, 1.0)),
                ..Default::default()
            },
        );

        // The one-shot places the window first; the keybind is then judged
        // against the unchanged shown state and hides, as it does today.
        assert!(shell.is_hidden());
        assert_eq!(
            viewport_commands(&ctx),
            vec![
                ViewportCommand::OuterPosition(pos2(560.0, 216.0)),
                ViewportCommand::Visible(true),
                ViewportCommand::Focus,
                ViewportCommand::Visible(false),
            ]
        );
    }

    #[test]
    fn a_summon_step_leaves_a_summon_command_for_the_adapter() {
        let mut shell = hidden_shell();
        let ctx = eframe::egui::Context::default();

        shell.logic(&ctx, summon_events(None));

        assert_eq!(
            shell.take_pending_visibility(),
            Some(VisibilityCommand::Summon)
        );
    }

    #[test]
    fn a_hide_step_leaves_a_hide_command_for_the_adapter() {
        let mut shell = settled_shell();
        let ctx = eframe::egui::Context::default();

        shell.logic(
            &ctx,
            FrameEvents {
                focus_lost: true,
                ..Default::default()
            },
        );

        assert_eq!(
            shell.take_pending_visibility(),
            Some(VisibilityCommand::Hide)
        );
    }

    #[test]
    fn a_visibility_command_is_taken_once_then_stays_gone_until_a_new_step() {
        let mut shell = settled_shell();
        let ctx = eframe::egui::Context::default();

        shell.logic(
            &ctx,
            FrameEvents {
                focus_lost: true,
                ..Default::default()
            },
        );
        assert_eq!(
            shell.take_pending_visibility(),
            Some(VisibilityCommand::Hide)
        );
        assert_eq!(shell.take_pending_visibility(), None);

        // The hidden window summons on the next keybind, leaving a new
        // command that drains once as well.
        shell.logic(&ctx, summon_events(None));
        assert_eq!(
            shell.take_pending_visibility(),
            Some(VisibilityCommand::Summon)
        );
        assert_eq!(shell.take_pending_visibility(), None);
    }

    #[test]
    fn a_workspace_change_and_a_keybind_summon_the_window_rather_than_hiding_it() {
        // The frame the user's repro judges: the window sits on an inactive
        // workspace with a pending workspace change, and the press means
        // "show it to me here" — a summon, never the hide-then-escape pair.
        let mut shell = settled_shell();
        let ctx = eframe::egui::Context::default();

        shell.logic(
            &ctx,
            FrameEvents {
                keybind_pressed: true,
                workspace_changed: true,
                ..Default::default()
            },
        );

        assert!(!shell.is_hidden());
        assert_eq!(
            shell.take_pending_visibility(),
            Some(VisibilityCommand::Summon)
        );
    }

    #[test]
    fn a_workspace_change_consumed_by_a_summon_does_not_hide_on_the_next_frame() {
        // The pending change is discarded by the summon frame that consumes
        // it, so the frame after the summon — carrying no new input — leaves
        // the summoned window shown.
        let mut shell = hidden_shell();
        let ctx = eframe::egui::Context::default();

        shell.logic(
            &ctx,
            FrameEvents {
                keybind_pressed: true,
                workspace_changed: true,
                ..Default::default()
            },
        );

        assert!(!shell.is_hidden());
        assert_eq!(
            shell.take_pending_visibility(),
            Some(VisibilityCommand::Summon)
        );

        shell.logic(&ctx, FrameEvents::default());

        assert!(!shell.is_hidden());
        assert_eq!(shell.take_pending_visibility(), None);
    }

    #[test]
    fn the_last_visibility_step_of_a_frame_wins() {
        let mut shell = settled_shell();
        let ctx = eframe::egui::Context::default();

        // A frame's events can never yield both steps (a focus loss needs the
        // window shown and unclicked, a summon needs it hidden or clicked), so
        // the net-effect contract is pinned at the step-execution seam: two
        // steps run in order, and the take returns the last command, never both.
        shell.carry_out_step(&ctx, Step::Summon, None);
        shell.carry_out_step(&ctx, Step::Hide, None);

        assert_eq!(
            shell.take_pending_visibility(),
            Some(VisibilityCommand::Hide)
        );
    }

    #[test]
    fn no_executed_visibility_step_leaves_no_visibility_command() {
        let mut fresh = unlaunched_shell();
        assert_eq!(fresh.take_pending_visibility(), None);

        // The first frame's one-shot placement summon is not a step, so a
        // first frame with no events still leaves the seam empty.
        let mut first_frame = unlaunched_shell();
        first_frame.logic(&eframe::egui::Context::default(), FrameEvents::default());
        assert_eq!(first_frame.take_pending_visibility(), None);

        let mut shell = settled_shell();
        shell.logic(&eframe::egui::Context::default(), FrameEvents::default());

        assert_eq!(shell.take_pending_visibility(), None);
    }

    #[test]
    fn a_keybind_while_shown_leaves_a_hide_command() {
        let mut shell = settled_shell();
        let ctx = eframe::egui::Context::default();

        shell.logic(
            &ctx,
            FrameEvents {
                keybind_pressed: true,
                ..Default::default()
            },
        );

        // The keybind resolves internally to a hide, so the seam only ever
        // carries the net intent.
        assert_eq!(
            shell.take_pending_visibility(),
            Some(VisibilityCommand::Hide)
        );
    }

    /// A shell past its first frame, so the one-shot summon cannot perturb
    /// the viewport commands a test is asserting.
    fn settled_shell() -> UiShell {
        let mut shell = UiShell::new(SettingsKeeper::load(None));
        shell.first_frame = false;
        shell
    }

    #[test]
    fn page_size_is_one_row_until_a_frame_measures_a_row() {
        let shell = settled_shell();
        assert!(shell.row_measure.is_none());
        assert_eq!(shell.page_size(), 1);
    }

    #[test]
    fn page_size_pages_by_the_rows_the_last_frame_measured() {
        let mut shell = settled_shell();
        shell.row_measure = Some(RowMeasure {
            viewport: 529.0,
            row_height: 35.0,
            gap: 3.0,
        });
        assert_eq!(shell.page_size(), 14);
    }

    /// The line heights the bundled font reports for the 13 px content face
    /// and the 11 px metadata face. Guards the history list's row-height
    /// derivation against bundled-font drift.
    #[test]
    fn the_bundled_font_reports_its_line_heights() {
        let ctx = eframe::egui::Context::default();
        install_fonts(&ctx);
        let mut measured = None;
        let output = ctx.run_ui(eframe::egui::RawInput::default(), |ui| {
            measured = Some(ui.painter().fonts_mut(|fonts| {
                (
                    fonts.row_height(&eframe::egui::FontId::new(
                        13.0,
                        eframe::egui::FontFamily::Proportional,
                    )),
                    fonts.row_height(&eframe::egui::FontId::new(
                        11.0,
                        eframe::egui::FontFamily::Proportional,
                    )),
                )
            }));
        });
        output.drop_without_applying_deltas();
        let (content, metadata) = measured.expect("the pass measures the fonts");
        assert!((content - 17.2).abs() < 0.1);
        assert!((metadata - 14.5).abs() < 0.1);
    }

    #[test]
    fn a_pane_drag_is_saved_only_on_release() {
        let mut shell = settled_shell();
        let ctx = eframe::egui::Context::default();
        shell.handle_gesture(&ctx, PaneGesture::GripDragStart, PANES_LEFT, PANES_WIDTH);
        shell.handle_gesture(&ctx, PaneGesture::GripDrag(400.0), PANES_LEFT, PANES_WIDTH);
        assert_eq!(shell.settings().left_pane_percent, 34);

        shell.handle_gesture(&ctx, PaneGesture::GripDragEnd, PANES_LEFT, PANES_WIDTH);
        assert_eq!(shell.settings().left_pane_percent, 50);
    }

    fn shell_with_two_entries() -> UiShell {
        let mut shell = settled_shell();
        shell.picker.capture(Capture::new(
            "alpha",
            RecencyTime::new(Duration::from_secs(1)),
        ));
        shell.picker.capture(Capture::new(
            "beta",
            RecencyTime::new(Duration::from_secs(2)),
        ));
        shell
    }

    /// Two entries matching the query "a", plus a newer one it filters out.
    fn shell_filtered_by_a() -> UiShell {
        let mut shell = shell_with_two_entries();
        shell.picker.capture(Capture::new(
            "zed",
            RecencyTime::new(Duration::from_secs(3)),
        ));
        shell.query = "a".to_owned();
        shell.picker.set_query("a");
        shell
    }

    /// `shell_filtered_by_a` with the Clear Filter Field choice saved as
    /// `choice` on the settings screen, which is then left.
    fn shell_filtered_by_a_under(choice: ClearFilterField) -> UiShell {
        let mut shell = shell_filtered_by_a();
        shell.open_settings();
        shell.handle_settings_event(
            &eframe::egui::Context::default(),
            SettingsEvent::ClearFilterField(choice),
            PANES_WIDTH,
        );
        shell.close_settings();
        shell
    }

    /// Asserts the field still reads "a", with the two results it filters to
    /// and "beta" highlighted.
    fn assert_field_kept(shell: &UiShell, choice: ClearFilterField) {
        assert_eq!(shell.query, "a", "{choice:?} cleared the field");
        assert_eq!(result_texts(shell), ["alpha", "beta"], "{choice:?}");
        assert_eq!(shell.picker.highlight(), Some(1), "{choice:?}");
        assert_eq!(
            shell.picker.highlighted().unwrap().text(),
            "beta",
            "{choice:?}"
        );
    }

    /// Asserts the field is empty, with the whole History shown and its
    /// newest entry highlighted.
    fn assert_field_cleared(shell: &UiShell) {
        assert_eq!(shell.query, "");
        assert_eq!(result_texts(shell), ["zed", "beta", "alpha"]);
        assert_eq!(shell.picker.highlight(), Some(0));
        assert_eq!(shell.picker.highlighted().unwrap().text(), "zed");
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
    }

    #[test]
    fn gear_action_keybind_and_done_all_leave_settings() {
        let mut shell = shell_with_two_entries();
        let ctx = eframe::egui::Context::default();
        shell.apply_action(&ctx, AppAction::OpenSettings);
        assert!(shell.settings_open());

        shell.logic(
            &ctx,
            FrameEvents {
                focus_lost: true,
                ..Default::default()
            },
        );
        assert!(shell.is_hidden());
        shell.logic(
            &ctx,
            FrameEvents {
                keybind_pressed: true,
                ..Default::default()
            },
        );
        assert!(!shell.settings_open());
        assert!(!shell.is_hidden());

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
        assert!(!shell.is_hidden());

        shell.logic(
            &ctx,
            FrameEvents {
                keybind_pressed: true,
                ..Default::default()
            },
        );

        assert!(shell.is_hidden());
        assert!(!shell.settings_open());
    }

    #[test]
    fn keybind_while_open_in_settings_leaves_settings_without_hiding() {
        let mut shell = shell_with_two_entries();
        shell.open_settings();

        shell.logic(
            &eframe::egui::Context::default(),
            FrameEvents {
                keybind_pressed: true,
                ..Default::default()
            },
        );

        assert!(!shell.settings_open());
        assert!(!shell.is_hidden());
    }

    #[test]
    fn keybind_while_open_during_capture_cancels_only_the_capture() {
        let mut shell = shell_with_two_entries();
        shell.open_settings();
        shell.start_capture();

        shell.logic(
            &eframe::egui::Context::default(),
            FrameEvents {
                keybind_pressed: true,
                ..Default::default()
            },
        );

        assert!(!shell.capturing_keybind);
        assert!(shell.settings_open());
        assert!(!shell.is_hidden());
    }

    #[test]
    fn keybind_while_open_hides_even_with_the_gear_focused() {
        let mut shell = shell_with_two_entries();
        shell.keyboard.handle(
            rappel_core::Key::Tab,
            rappel_core::Modifiers::default(),
            rappel_core::KeyContext {
                has_highlight: true,
            },
        );
        assert_eq!(shell.keyboard.focus(), Focus::Gear);

        shell.logic(
            &eframe::egui::Context::default(),
            FrameEvents {
                keybind_pressed: true,
                ..Default::default()
            },
        );

        assert!(shell.is_hidden());
    }

    #[test]
    fn a_pane_press_while_the_gear_is_focused_returns_focus_to_the_filter() {
        let mut shell = shell_with_two_entries();
        shell.keyboard.handle(
            rappel_core::Key::Tab,
            rappel_core::Modifiers::default(),
            rappel_core::KeyContext {
                has_highlight: true,
            },
        );
        assert_eq!(shell.keyboard.focus(), Focus::Gear);

        shell.handle_pane_event(&eframe::egui::Context::default(), PaneEvent::PanePressed);

        assert_eq!(shell.keyboard.focus(), Focus::Filter);
    }

    #[test]
    fn rebinding_saves_the_combo_and_queues_it_for_the_os_adapter() {
        let mut shell = shell_with_two_entries();
        let ctx = eframe::egui::Context::default();
        shell.open_settings();
        shell.finish_capture(&ctx, ctrl_k());
        assert!(shell.take_keybind_change().is_none());

        shell.start_capture();
        shell.finish_capture(&ctx, ctrl_k());

        assert_eq!(shell.settings().keybind, ctrl_k());
        assert!(!shell.capturing_keybind);
        assert_eq!(
            shell.take_keybind_change(),
            Some(KeybindChange {
                previous: Keybind::default(),
                current: ctrl_k(),
            })
        );
        assert!(shell.take_keybind_change().is_none());
    }

    #[test]
    fn a_failed_registration_requires_a_rebind_without_deleting_the_saved_combo() {
        let mut shell = shell_with_two_entries();
        shell.report_keybind_registration(KeybindRegistration::Failed);

        assert!(shell.settings_open());
        assert_eq!(
            shell.keeper.keybind_registration(),
            KeybindRegistration::Failed
        );
        assert_eq!(shell.settings().keybind, Keybind::default());

        shell.report_keybind_registration(KeybindRegistration::Registered);
        assert_eq!(
            shell.keeper.keybind_registration(),
            KeybindRegistration::Registered
        );
    }

    #[test]
    fn restore_defaults_resets_every_knob_and_derived_state() {
        let settings = Settings {
            max_entries: 7,
            left_pane_percent: 90,
            filter_mode: FilterMode::Substring,
            keybind: ctrl_k(),
            left_pane_metadata: LeftPaneMetadata::age(),
            right_pane_line_numbers: false,
            ..Settings::default()
        };
        let mut shell = UiShell::new(SettingsKeeper::new(settings, None));
        shell.open_settings();
        shell.start_capture();

        shell.restore_defaults(&eframe::egui::Context::default());

        assert_eq!(shell.settings(), &Settings::default());
        assert!(!shell.capturing_keybind);
        assert_eq!(shell.settings_form.draft(NumberField::MaxEntries), 1000.0);
        assert_eq!(
            shell.settings_form.draft(NumberField::LeftPanePercent),
            34.0
        );
        assert_eq!(shell.take_keybind_change().unwrap().previous, ctrl_k());
    }

    #[test]
    fn an_out_of_range_number_is_neither_applied_nor_persisted() {
        let mut shell = shell_with_two_entries();
        let ctx = eframe::egui::Context::default();
        shell.open_settings();

        shell.settings_form.set_draft(NumberField::WindowWidth, 100);
        shell.handle_settings_event(
            &ctx,
            SettingsEvent::Number(NumberField::WindowWidth),
            PANES_WIDTH,
        );
        assert_eq!(shell.settings().window_width, 800);
        assert!(
            shell
                .settings_form
                .validation_message(NumberField::WindowWidth)
                .is_some()
        );

        shell.settings_form.set_draft(NumberField::WindowWidth, 900);
        shell.handle_settings_event(
            &ctx,
            SettingsEvent::Number(NumberField::WindowWidth),
            PANES_WIDTH,
        );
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
        shell.handle_settings_event(
            &ctx,
            SettingsEvent::FilterMode(FilterMode::Substring),
            PANES_WIDTH,
        );

        assert_eq!(shell.settings().filter_mode, FilterMode::Substring);

        assert_eq!(shell.picker.mode(), FilterMode::Fuzzy);
        assert_eq!(shell.picker.highlight(), Some(1));

        shell.close_settings();
        assert_eq!(shell.picker.mode(), FilterMode::Substring);
        assert_eq!(result_texts(&shell), ["beta", "alpha"]);
        assert_eq!(shell.picker.highlight(), Some(0));
    }

    #[test]
    fn the_visibility_pill_stores_its_percent_and_shows_it_in_the_form() {
        let mut shell = shell_with_two_entries();
        let ctx = eframe::egui::Context::default();
        shell.open_settings();

        shell.handle_settings_event(&ctx, SettingsEvent::RightPane(false), PANES_WIDTH);
        assert_eq!(shell.settings().left_pane_percent, 100);
        assert_eq!(
            shell.settings_form.draft(NumberField::LeftPanePercent),
            100.0
        );

        shell.handle_settings_event(&ctx, SettingsEvent::RightPane(true), PANES_WIDTH);
        assert_eq!(shell.settings().left_pane_percent, 34);
        assert_eq!(
            shell.settings_form.draft(NumberField::LeftPanePercent),
            34.0
        );
    }

    #[test]
    fn the_line_numbers_toggle_stores_and_applies_its_value() {
        let mut shell = shell_with_two_entries();
        let ctx = eframe::egui::Context::default();
        shell.open_settings();

        shell.handle_settings_event(
            &ctx,
            SettingsEvent::RightPaneLineNumbers(false),
            PANES_WIDTH,
        );
        assert!(!shell.settings().right_pane_line_numbers);

        shell.handle_settings_event(&ctx, SettingsEvent::RightPaneLineNumbers(true), PANES_WIDTH);
        assert!(shell.settings().right_pane_line_numbers);
    }

    #[test]
    fn the_clear_filter_field_choice_stores_and_applies_its_value() {
        let mut shell = shell_with_two_entries();
        let ctx = eframe::egui::Context::default();
        shell.open_settings();

        shell.handle_settings_event(
            &ctx,
            SettingsEvent::ClearFilterField(ClearFilterField::Always),
            PANES_WIDTH,
        );
        assert_eq!(
            shell.settings().clear_filter_field,
            ClearFilterField::Always
        );

        shell.handle_settings_event(
            &ctx,
            SettingsEvent::ClearFilterField(ClearFilterField::OnSelection),
            PANES_WIDTH,
        );
        assert_eq!(
            shell.settings().clear_filter_field,
            ClearFilterField::OnSelection
        );
    }

    #[test]
    fn a_tighter_entry_limit_is_enforced_when_settings_close() {
        let mut shell = shell_with_two_entries();
        shell.picker.capture(Capture::new(
            "gamma",
            RecencyTime::new(Duration::from_secs(3)),
        ));
        shell.picker.highlight_rank(1);
        let ctx = eframe::egui::Context::default();
        shell.open_settings();
        shell.settings_form.set_draft(NumberField::MaxEntries, 2);

        shell.handle_settings_event(
            &ctx,
            SettingsEvent::Number(NumberField::MaxEntries),
            PANES_WIDTH,
        );
        assert_eq!(shell.settings().max_entries, 2);
        assert_eq!(result_texts(&shell), ["gamma", "beta", "alpha"]);
        shell.close_settings();

        assert_eq!(result_texts(&shell), ["gamma", "beta"]);
        assert_eq!(shell.picker.highlighted().unwrap().text(), "beta");
    }

    /// One painted text shape: its full text, painted centre, galley width and
    /// effective glyph colour, for geometry and colour assertions.
    #[derive(Clone)]
    struct PaintedText {
        text: String,
        centre: Pos2,
        width: f32,
        colour: Color32,
    }

    /// Every text shape the frame painted. The root ui paints into the
    /// background layer, so this sees all panel content.
    fn painted_texts(ui: &mut eframe::egui::Ui) -> Vec<PaintedText> {
        let mut texts = Vec::new();
        ui.painter().for_each_shape(|clipped| {
            if let eframe::egui::Shape::Text(shape) = &clipped.shape {
                // A colour-less RichText paints in the style colour, which the
                // shape carries as its fallback; an explicit colour wins.
                let colour = shape
                    .galley
                    .job
                    .sections
                    .first()
                    .map(|section| {
                        if section.format.color == Color32::PLACEHOLDER {
                            shape.fallback_color
                        } else {
                            section.format.color
                        }
                    })
                    .unwrap_or(Color32::PLACEHOLDER);
                // The galley rect is shape-local, so the pos translates it.
                let centre = shape.galley.rect.center();
                texts.push(PaintedText {
                    text: shape.galley.job.text.clone(),
                    centre: pos2(shape.pos.x + centre.x, shape.pos.y + centre.y),
                    width: shape.galley.size().x,
                    colour,
                });
            }
        });
        texts
    }

    /// A fresh context with the bundled faces, so the gear glyph resolves,
    /// and the app's input options, so click qualification matches production.
    fn frame_context() -> eframe::egui::Context {
        let ctx = eframe::egui::Context::default();
        install_fonts(&ctx);
        install_input_options(&ctx);
        ctx
    }

    /// Renders one frame of the shell in an 800x600 window carrying the given
    /// events, and reports the frame's painted text shapes.
    fn render_frame(
        shell: &mut UiShell,
        ctx: &eframe::egui::Context,
        events: Vec<Event>,
    ) -> Vec<PaintedText> {
        render_frame_at_time(shell, ctx, events, None)
    }

    /// Renders one frame at the given clock instant, so a press's hold is
    /// measured against a known start. `None` lets egui advance its own clock
    /// by `predicted_dt`, as the platform does between frames.
    fn render_frame_at_time(
        shell: &mut UiShell,
        ctx: &eframe::egui::Context,
        events: Vec<Event>,
        time: Option<f64>,
    ) -> Vec<PaintedText> {
        let raw = RawInput {
            screen_rect: Some(window_rect()),
            events,
            time,
            ..Default::default()
        };
        let mut texts = Vec::new();
        let output = ctx.run_ui(raw, |ui| {
            shell.ui(ui);
            texts.extend(painted_texts(ui));
        });
        output.drop_without_applying_deltas();
        texts
    }

    fn find_text<'a>(texts: &'a [PaintedText], content: &str) -> &'a PaintedText {
        texts
            .iter()
            .find(|text| text.text == content)
            .unwrap_or_else(|| panic!("no painted text named {content:?}"))
    }

    /// The one painted text shape named `content`, read from a fresh frame.
    fn painted_text(
        shell: &mut UiShell,
        ctx: &eframe::egui::Context,
        content: &str,
    ) -> PaintedText {
        find_text(&render_frame(shell, ctx, Vec::new()), content).clone()
    }

    fn click_at(pos: Pos2) -> Vec<Event> {
        vec![
            Event::PointerMoved(pos),
            Event::PointerButton {
                pos,
                button: PointerButton::Primary,
                pressed: true,
                modifiers: Modifiers::NONE,
            },
            Event::PointerButton {
                pos,
                button: PointerButton::Primary,
                pressed: false,
                modifiers: Modifiers::NONE,
            },
        ]
    }

    /// The events of one frame carrying a press at `pos`, the first frame of a
    /// drag.
    fn press_at(pos: Pos2) -> Vec<Event> {
        vec![
            Event::PointerMoved(pos),
            Event::PointerButton {
                pos,
                button: PointerButton::Primary,
                pressed: true,
                modifiers: Modifiers::NONE,
            },
        ]
    }

    /// The events of one frame carrying a release at `pos`, the last frame of a
    /// drag.
    fn release_at(pos: Pos2) -> Vec<Event> {
        vec![Event::PointerButton {
            pos,
            button: PointerButton::Primary,
            pressed: false,
            modifiers: Modifiers::NONE,
        }]
    }

    /// Renders one frame carrying the given events, and reports the texts egui
    /// asked the platform to copy, in frame order. A copy command is what the
    /// system clipboard receives.
    fn copied_texts(
        shell: &mut UiShell,
        ctx: &eframe::egui::Context,
        events: Vec<Event>,
    ) -> Vec<String> {
        let raw = RawInput {
            screen_rect: Some(window_rect()),
            events,
            ..Default::default()
        };
        let output = ctx.run_ui(raw, |ui| {
            shell.ui(ui);
        });
        let copied: Vec<String> = output
            .platform_output
            .commands
            .iter()
            .filter_map(|command| match command {
                OutputCommand::CopyText(text) => Some(text.clone()),
                _ => None,
            })
            .collect();
        output.drop_without_applying_deltas();
        copied
    }

    /// The x where the left pane ends, from the shell's own pane geometry, so
    /// tests can tell the two panes' painted text apart.
    fn panes_split_x(shell: &UiShell) -> f32 {
        crate::layout::PANEL_MARGIN
            + crate::layout::pane_layout(
                crate::layout::panes_width(window_rect().width()),
                shell.keeper.values().left_pane_percent,
            )
            .left
    }

    /// A shell with the one given entry captured and highlighted, under the
    /// default settings: white-space hints Visible, the Details pane's
    /// line-number gutter on, no metadata lines.
    fn shell_with_marked_entry(text: &str) -> UiShell {
        let mut shell = UiShell::new(SettingsKeeper::new(Settings::default(), None));
        shell.first_frame = false;
        shell
            .picker
            .capture(Capture::new(text, RecencyTime::new(Duration::from_secs(1))));
        shell.picker.highlight_rank(0);
        shell
    }

    /// Two entries and the newest highlighted, with the History pane's
    /// metadata line on. The Details pane shows its metadata line whenever an
    /// entry is highlighted.
    fn shell_with_entry_metadata() -> UiShell {
        let settings = Settings {
            left_pane_metadata: LeftPaneMetadata::all(),
            ..Settings::default()
        };
        let mut shell = UiShell::new(SettingsKeeper::new(settings, None));
        shell.first_frame = false;
        shell.picker.capture(Capture::new(
            "alpha",
            RecencyTime::new(Duration::from_secs(1)),
        ));
        shell.picker.capture(Capture::new(
            "beta",
            RecencyTime::new(Duration::from_secs(2)),
        ));
        shell.picker.highlight_rank(0);
        shell
    }

    #[test]
    fn the_settings_title_is_painted_in_the_accent() {
        let mut shell = settled_shell();
        shell.open_settings();

        assert_eq!(
            painted_text(&mut shell, &frame_context(), "Rappel Settings").colour,
            ACCENT,
            "the title is not in the accent"
        );
    }

    /// The form reads top to bottom in one fixed order, and White-space hints
    /// sits in Display where it falls alphabetically. Every label in `order`
    /// is painted exactly once on the settings screen.
    #[test]
    fn the_settings_rows_run_in_the_display_filtering_history_order() {
        let mut shell = settled_shell();
        shell.open_settings();
        let ctx = frame_context();
        // The grid's first frame is a sizing pass; the second is the settled
        // one whose geometry the order is read from.
        render_frame(&mut shell, &ctx, Vec::new());
        let texts = render_frame(&mut shell, &ctx, Vec::new());

        let order = [
            "Global Keybind",
            "Display",
            "Left-Pane Metadata",
            "Left-Pane Width",
            "Right-Pane Visibility",
            "Right-Pane Line Numbers",
            "White-space hints",
            "Window Width",
            "Window Height",
            "Filtering",
            "Clear Filter Field",
            "History Limits",
            "Maximum Entry Count",
            "Total History Size Budget",
            "Age Window",
            "Restore defaults",
        ];
        for pair in order.windows(2) {
            let above = find_text(&texts, pair[0]);
            let below = find_text(&texts, pair[1]);
            assert!(
                above.centre.y < below.centre.y,
                "{:?} at {} is not above {:?} at {}",
                pair[0],
                above.centre.y,
                pair[1],
                below.centre.y,
            );
        }
    }

    /// A drag over the settings screen's static text selects nothing, so the
    /// copy key copies nothing. The History and Details panes keep their own
    /// selection, which their drag-and-copy tests pin.
    #[test]
    fn a_drag_across_settings_text_copies_nothing() {
        let mut shell = settled_shell();
        shell.open_settings();
        // One context for the whole drag: egui hit-tests a frame's presses
        // against the widgets the previous frame painted.
        let ctx = frame_context();
        let texts = render_frame(&mut shell, &ctx, Vec::new());

        for content in ["Rappel Settings", "Global Keybind", "MiB"] {
            let text = find_text(&texts, content);
            let press = pos2(text.centre.x - text.width / 2.0 + 1.0, text.centre.y);
            let drag_to = pos2(text.centre.x + text.width / 2.0 - 1.0, text.centre.y);
            copied_texts(&mut shell, &ctx, press_at(press));
            copied_texts(&mut shell, &ctx, vec![Event::PointerMoved(drag_to)]);
            copied_texts(&mut shell, &ctx, release_at(drag_to));

            let copied = copied_texts(&mut shell, &ctx, vec![Event::Copy]);
            assert!(
                copied.is_empty(),
                "a drag over {content:?} copied {copied:?}"
            );
        }
    }

    #[test]
    fn the_done_label_shares_the_gears_vertical_centre() {
        let mut shell = settled_shell();

        let gear_centre_y = painted_text(&mut shell, &frame_context(), GEAR_GLYPH)
            .centre
            .y;

        shell.open_settings();
        let done_centre_y = painted_text(&mut shell, &frame_context(), "Done").centre.y;

        assert!(
            (gear_centre_y - done_centre_y).abs() <= 1.0,
            "gear centre {gear_centre_y} is not on the Done centre {done_centre_y}"
        );
    }

    #[test]
    fn a_click_on_the_gear_opens_settings_and_on_done_closes_it() {
        let mut shell = settled_shell();
        // One context for the whole workflow: egui hit-tests a frame's clicks
        // against the widgets the previous frame painted, so a fresh context
        // per frame would have nothing to hit.
        let ctx = frame_context();

        let gear_centre = painted_text(&mut shell, &ctx, GEAR_GLYPH).centre;

        render_frame(&mut shell, &ctx, click_at(gear_centre));
        assert!(shell.settings_open());

        // One settled frame of the settings screen, so the next frame's
        // hit-test sees Done where the gear sat.
        render_frame(&mut shell, &ctx, Vec::new());

        render_frame(&mut shell, &ctx, click_at(gear_centre));
        assert!(!shell.settings_open());
    }

    /// A press held a full second — past egui's default click-duration limit —
    /// and released on the same spot still opens settings, because the app
    /// raises that limit so a hesitant gear click qualifies.
    #[test]
    fn a_slow_click_on_the_gear_still_opens_settings() {
        let mut shell = settled_shell();
        // One context for the whole workflow: egui hit-tests a frame's clicks
        // against the widgets the previous frame painted, so a fresh context
        // per frame would have nothing to hit.
        let ctx = frame_context();

        let gear_centre = painted_text(&mut shell, &ctx, GEAR_GLYPH).centre;

        // Press at the clock's zero, hold through a silent frame, and release
        // a second later on the same spot.
        render_frame_at_time(&mut shell, &ctx, press_at(gear_centre), Some(0.0));
        render_frame_at_time(&mut shell, &ctx, Vec::new(), None);
        render_frame_at_time(&mut shell, &ctx, release_at(gear_centre), Some(1.0));

        assert!(shell.settings_open());
    }

    /// A drag from one History row's text into the next row's text crosses the
    /// first row's metadata line. The copy carries both rows' entry text and
    /// no metadata, because the metadata lines are not selectable.
    #[test]
    fn a_drag_across_history_rows_copies_entry_text_and_no_metadata() {
        let mut shell = shell_with_entry_metadata();
        // One context for the whole drag: egui hit-tests a frame's presses
        // against the widgets the previous frame painted.
        let ctx = frame_context();

        // One settled frame, so the press frames hit-test the rows' widgets.
        let texts = render_frame(&mut shell, &ctx, Vec::new());
        let split_x = panes_split_x(&shell);
        let first_row = find_text(&texts, "beta");
        assert!(
            first_row.centre.x < split_x,
            "the first row is not in the History pane"
        );
        let second_row = find_text(&texts, "alpha");
        assert!(
            second_row.centre.x < split_x,
            "the second row is not in the History pane"
        );

        // Press the first row's first character and drag to the second row's
        // last character. The drag crosses the first row's metadata line.
        let press = pos2(
            first_row.centre.x - first_row.width / 2.0 + 1.0,
            first_row.centre.y,
        );
        let drag_to = pos2(
            second_row.centre.x + second_row.width / 2.0 - 1.0,
            second_row.centre.y,
        );
        copied_texts(&mut shell, &ctx, press_at(press));
        copied_texts(&mut shell, &ctx, vec![Event::PointerMoved(drag_to)]);
        copied_texts(&mut shell, &ctx, release_at(drag_to));

        // The copy key on a settled frame, as Ctrl-C arrives.
        let copied = copied_texts(&mut shell, &ctx, vec![Event::Copy]);
        assert_eq!(
            copied.len(),
            1,
            "the copy key issued {} copies",
            copied.len()
        );
        let text = &copied[0];
        assert!(
            text.contains("beta") && text.contains("alpha"),
            "the copy lost the dragged rows: {text:?}"
        );
        assert!(
            !text.contains("chars") && !text.contains("lines"),
            "the copy took the metadata line: {text:?}"
        );
    }

    /// A drag that starts in the Details pane's entry text and crosses its
    /// metadata line, which sits above the text. The copy carries the entry
    /// text and no metadata, because the metadata lines are not selectable.
    #[test]
    fn a_drag_across_the_details_metadata_line_copies_entry_text_and_no_metadata() {
        let mut shell = shell_with_entry_metadata();
        let ctx = frame_context();

        let texts = render_frame(&mut shell, &ctx, Vec::new());
        let split_x = panes_split_x(&shell);
        let content = texts
            .iter()
            .find(|text| text.text == "beta" && text.centre.x > split_x)
            .expect("the Details pane paints no entry text");
        let metadata = texts
            .iter()
            .find(|text| text.text.contains("chars") && text.centre.x > split_x)
            .expect("the Details pane paints no metadata");

        // Press the entry text's last character and drag up into the metadata
        // line above it.
        let press = pos2(
            content.centre.x + content.width / 2.0 - 1.0,
            content.centre.y,
        );
        let drag_to = pos2(
            metadata.centre.x - metadata.width / 2.0 + 1.0,
            metadata.centre.y,
        );
        copied_texts(&mut shell, &ctx, press_at(press));
        copied_texts(&mut shell, &ctx, vec![Event::PointerMoved(drag_to)]);
        copied_texts(&mut shell, &ctx, release_at(drag_to));

        let copied = copied_texts(&mut shell, &ctx, vec![Event::Copy]);
        assert_eq!(
            copied.len(),
            1,
            "the copy key issued {} copies",
            copied.len()
        );
        let text = &copied[0];
        assert!(
            text.contains("beta"),
            "the copy lost the dragged entry: {text:?}"
        );
        assert!(
            !text.contains("chars") && !text.contains("lines"),
            "the copy took the metadata line: {text:?}"
        );
    }

    /// A drag over one History entry whose whitespace carries marks: the
    /// copy is the entry's source slice, edge whitespace included, exactly,
    /// and holds no mark glyph. The marks are decoration painted over the
    /// galley, so egui's selection copy never sees them; the frame's mark
    /// asserts guard that the entry was in fact marked, so a leak could not
    /// pass unnoticed. This constrains the row layout: it must not justify
    /// the label, or a justified layout places edge whitespace outside the
    /// label's selectable rect, where no press can reach it.
    #[test]
    fn a_drag_over_a_marked_history_entry_copies_the_source_slice_and_no_marks() {
        const ENTRY: &str = "  alpha\tbeta  gamma  ";
        let mut shell = shell_with_marked_entry(ENTRY);
        // One context for the whole drag: egui hit-tests a frame's presses
        // against the widgets the previous frame painted.
        let ctx = frame_context();

        // One settled frame, so the press frames hit-test the row's widget.
        let texts = render_frame(&mut shell, &ctx, Vec::new());
        let split_x = panes_split_x(&shell);
        let row = find_text(&texts, ENTRY);
        assert!(
            row.centre.x < split_x,
            "the marked row is not in the History pane"
        );
        // The row is marked: the frame paints both mark glyphs over the
        // History pane as separate shapes, never inside the row's galley.
        let marks_painted = |glyph: char| {
            texts
                .iter()
                .any(|text| text.text == glyph.to_string() && text.centre.x < split_x)
        };
        assert!(
            marks_painted(HINT_GLYPH),
            "the frame paints no space marks over the marked row"
        );
        assert!(
            marks_painted(TAB_HINT_GLYPH),
            "the frame paints no tab mark over the marked row"
        );

        // Press the row's first character and drag to its last character,
        // past the egui click threshold, then release.
        let press = pos2(row.centre.x - row.width / 2.0 + 1.0, row.centre.y);
        let drag_to = pos2(row.centre.x + row.width / 2.0 - 1.0, row.centre.y);
        copied_texts(&mut shell, &ctx, press_at(press));
        copied_texts(&mut shell, &ctx, vec![Event::PointerMoved(drag_to)]);
        copied_texts(&mut shell, &ctx, release_at(drag_to));

        // The copy key on a settled frame, as Ctrl-C arrives. Exact equality
        // catches any mark glyph or altered whitespace in the copy.
        let copied = copied_texts(&mut shell, &ctx, vec![Event::Copy]);
        assert_eq!(
            copied.len(),
            1,
            "the copy key issued {} copies",
            copied.len()
        );
        assert_eq!(copied[0], ENTRY, "the copy is not the source slice");
    }

    /// A drag over one Details entry whose leading and trailing whitespace
    /// carries marks: the copy is the entry's source slice, exactly, edge
    /// whitespace included, and holds no mark glyph. The Details label is not
    /// justified, so its edge whitespace stays inside the galley rect and
    /// selectable.
    #[test]
    fn a_drag_over_a_marked_details_entry_copies_the_source_slice_and_no_marks() {
        const ENTRY: &str = "  alpha\tbeta  ";
        let mut shell = shell_with_marked_entry(ENTRY);
        let ctx = frame_context();

        let texts = render_frame(&mut shell, &ctx, Vec::new());
        let split_x = panes_split_x(&shell);
        let content = texts
            .iter()
            .find(|text| text.text == ENTRY && text.centre.x > split_x)
            .expect("the Details pane paints no entry text");
        // The entry is marked: the frame paints both mark glyphs over the
        // Details pane as separate shapes, never inside the label's galley.
        let marks_painted = |glyph: char| {
            texts
                .iter()
                .any(|text| text.text == glyph.to_string() && text.centre.x > split_x)
        };
        assert!(
            marks_painted(HINT_GLYPH),
            "the frame paints no space marks over the marked entry"
        );
        assert!(
            marks_painted(TAB_HINT_GLYPH),
            "the frame paints no tab mark over the marked entry"
        );

        // Press the entry's first character and drag to its last character,
        // past the egui click threshold, then release.
        let press = pos2(
            content.centre.x - content.width / 2.0 + 1.0,
            content.centre.y,
        );
        let drag_to = pos2(
            content.centre.x + content.width / 2.0 - 1.0,
            content.centre.y,
        );
        copied_texts(&mut shell, &ctx, press_at(press));
        copied_texts(&mut shell, &ctx, vec![Event::PointerMoved(drag_to)]);
        copied_texts(&mut shell, &ctx, release_at(drag_to));

        let copied = copied_texts(&mut shell, &ctx, vec![Event::Copy]);
        assert_eq!(
            copied.len(),
            1,
            "the copy key issued {} copies",
            copied.len()
        );
        assert_eq!(copied[0], ENTRY, "the copy is not the source slice");
    }
}
