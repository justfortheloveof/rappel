//! Adapter boundary for the egui user interface.
//!
//! Widgets translate egui events and core state; all policy stays in
//! `rappel-core`. The shell owns no clipboard or keybind handles.

mod format;
mod header_logo;
mod image_preview;
mod input;
mod layout;
mod line_window;
mod logo;
mod marked_label;
mod settings_form;
mod settings_view;
mod splash;
mod splash_logo;
mod view;
mod viewport_units;
mod visibility;
mod window_size;

pub use logo::{FittedLogo, rasterize_fitted_logo};

use std::time::{Duration, Instant};

use eframe::egui;
use egui_extras::{Size, StripBuilder};
use rappel_core::{
    AppAction, Capture, CapturedContent, CursorMonitor, EntryId, Focus, InterfaceScaleStep,
    KeyContext, Keybind, KeybindChange, KeybindRegistration, Keyboard, Picker, RecencyTime,
    RestoreOutcome, SelectionRequest, SettingChange, Settings, SettingsEffects, SettingsKeeper,
    WINDOW_HEIGHT_RANGE, WINDOW_WIDTH_RANGE, WindowSize, WorkArea, placement,
};

use crate::format::HighlightedEntry;
use crate::header_logo::HeaderLogo;
use crate::image_preview::ImagePreview;
use crate::input::{CaptureOutcome, take_capture_key, take_zoom_shortcut};
use crate::layout::{PaneSplit, RowMeasure};
use crate::line_window::LineGeometry;
use crate::settings_form::SettingsForm;
use crate::settings_view::{SettingsEvent, SettingsView};
use crate::splash::{LaunchPhase, SplashEnd, SplashState};
use crate::view::{FilterRowReport, LeftPaneView, PaneEvent, PaneGesture, RightPaneView};
use crate::viewport_units::ViewportUnits;
use crate::visibility::{Step, Visibility};
use crate::window_size::WindowSizeWatch;

/// The accent colour is the only hardcoded purple, and every other purple in
/// the interface is computed from it, never retyped; the match green stays an
/// independent hardcoded semantic colour, and egui's named constants (red,
/// white, transparent) stay as they are.
pub const ACCENT: egui::Color32 = egui::Color32::from_rgb(0x78, 0x50, 0xef);
/// The accent family's translucent alpha, out of 255.
pub(crate) const ACCENT_ALPHA: u8 = 64;
/// The accent at the family's translucent alpha, computed from the accent
/// constant's own channels.
pub(crate) const fn accent_fill() -> egui::Color32 {
    egui::Color32::from_rgba_unmultiplied_const(ACCENT.r(), ACCENT.g(), ACCENT.b(), ACCENT_ALPHA)
}
// Chips are the match green composited over the panel at a low alpha.
const fn match_chip(alpha: u8) -> egui::Color32 {
    egui::Color32::from_rgba_unmultiplied_const(0x50, 0xef, 0x78, alpha)
}
const MATCH_INK: egui::Color32 = egui::Color32::from_rgb(0x50, 0xef, 0x78);
const MATCH_CHIP: egui::Color32 = match_chip(41);
pub(crate) const FILTER_ROW_HEIGHT: f32 = 36.0;
const GEAR_SIZE: f32 = 22.0;
// U+EB51 (nf-cod-settings_gear) is supplied by the bundled Regular face.
const GEAR_GLYPH: &str = "\u{EB51}";
const GEAR_FONT_SIZE: f32 = 18.0;
// In that face the glyph has advance 600/1000 em and ink bbox -5…844, so its
// ink centre sits ((844 - 5) / 2 - 600 / 2) / 1000 × 18 px ≈ 2.15 px right of
// the advance centre that Align2::CENTER_CENTER uses. Paint that much left.
const GEAR_X_OFFSET: f32 = 2.15;

/// The egui zoom factor for a whole-percent Interface Scale.
fn zoom_factor(percent: u16) -> f32 {
    f32::from(percent) / 100.0
}

/// Named family holding the bundled ExtraBold face used for matched characters.
pub const BOLD_FONT_NAME: &str = "rappel-bold";

/// Installs the bundled JetBrains Mono NL Nerd Font faces as the only
/// configured font family: Regular for proportional and monospace text, and
/// ExtraBold under the named family used for matched characters. Glyphs absent
/// from these faces are resolved on demand from system fonts. egui 0.37 has no
/// font-weight field, so `RichText::strong()` only changes colour and bold
/// needs a separate face.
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
/// preset with the resting thumb at 50% of the theme's neutral widget colour
/// so an overflowing pane shows its 2 px thumb without a hover, expanding on
/// hover to the reserved 8 px band. Hovering or dragging keeps the same
/// opacity as hovering the pane and the inactive widget ink, so the bar only
/// widens; the halo, animation and zero allocated width stay the preset's.
/// The hovered and active widget inks are frozen to the inactive ink because
/// egui colours the scroll bar handle from those global widget visuals.
pub fn install_style(ctx: &egui::Context) {
    // One pass over both theme styles: the scroll bar is theme-independent.
    ctx.all_styles_mut(|style| {
        style.spacing.scroll = egui::style::ScrollStyle::floating();
        let scroll = &mut style.spacing.scroll;
        scroll.bar_width = layout::SCROLL_BAR_WIDTH;
        scroll.dormant_handle_opacity = DORMANT_HANDLE_OPACITY;
        scroll.interact_handle_opacity = scroll.active_handle_opacity;
        let inactive_ink = style.visuals.widgets.inactive.fg_stroke.color;
        style.visuals.widgets.hovered.fg_stroke.color = inactive_ink;
        style.visuals.widgets.active.fg_stroke.color = inactive_ink;
    });
}

/// The longest a press is held and still counted as a click, in seconds. The
/// framework's 0.8 s default rejects a hesitant gear click — press held well
/// over a second, then released — so the gear never opens settings.
const MAX_CLICK_DURATION_SECONDS: f64 = 2.0;

/// Installs the application's egui input options: the click-duration limit
/// raised from the framework default, so a click held for over a second still
/// counts, and the built-in keyboard zoom disabled so the persisted interface
/// scale is the only keyboard zoom path. The click-distance limit stays at the
/// framework default: raising it would delay the pane divider's drag decision.
pub fn install_input_options(ctx: &egui::Context) {
    ctx.options_mut(|options| {
        options.input_options.max_click_duration = MAX_CLICK_DURATION_SECONDS;
        options.zoom_with_keyboard = false;
    });
}

/// The input a frame carries, judged against the visibility the frame started
/// with.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct FrameEvents {
    /// The Restore outcomes reported since the last frame, processed before
    /// the captures so a capture after an accepted outcome stays newest.
    pub restore_outcomes: Vec<RestoreOutcome>,
    /// The captured content queued since the last frame.
    pub captures: Vec<CapturedContent>,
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

/// The one Selection waiting for its Restore outcome, together with the
/// one-shot write staged for the OS adapter.
struct PendingSelection {
    request: SelectionRequest,
    write: Option<CapturedContent>,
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
    pending_selection: Option<PendingSelection>,
    pending_visibility: Option<VisibilityCommand>,
    pane_split: PaneSplit,
    /// The left pane's rows as the last frame that drew one measured them:
    /// `logic()` runs before `ui()`, so paging reads the previous frame.
    row_measure: Option<RowMeasure>,
    /// The Details pane's per-line geometry for the highlighted Entry, kept
    /// between frames so only lines that were painted are measured and the
    /// rest keep their character-count estimate. Dropped when the pane hides
    /// or shows no highlighted Entry.
    line_geometry: Option<LineGeometry>,
    /// The one-slot image preview for the highlighted Entry, dropped when the
    /// pane hides, the highlight leaves its entry or Settings opens.
    image_preview: ImagePreview,
    previous_highlight: HighlightSnapshot,
    scroll_left: bool,
    scroll_right_top: bool,
    screen: Screen,
    settings_form: SettingsForm,
    header_logo: HeaderLogo,
    capturing_keybind: bool,
    /// A failed keybind registration was reported during the launch splash;
    /// settings opens once when the picker is first summoned.
    open_settings_on_next_summon: bool,
    pending_keybind_change: Option<KeybindChange>,
    /// The first frame still needs the one-shot summon that places the
    /// window before its first painted frame.
    first_frame: bool,
    visibility: Visibility,
    launch_phase: LaunchPhase,
    /// Set when a splash ending enters the hidden picker handoff; consumed once
    /// by the OS adapter.
    pending_shadow_restore: bool,
}

/// Centers a physical window size in a work area and sends its top-left as
/// the viewport's `OuterPosition`.
fn send_placement(
    ctx: &egui::Context,
    units: ViewportUnits,
    work_area: WorkArea,
    size: rappel_core::Size,
) -> egui::Pos2 {
    let top_left = placement(work_area, size);
    let position = units.outer_position_from_physical(top_left);
    ctx.send_viewport_cmd(egui::ViewportCommand::OuterPosition(position));
    position
}

/// Centers the outer frame in the cursor monitor's work area before the
/// window is shown. A minimized window reports no outer rect, so there is
/// nothing to place and the summon shows it where it last sat.
fn place_on_cursor_monitor(ctx: &egui::Context, cursor_monitor: CursorMonitor) {
    let Some(outer_rect) = ctx.input(|input| input.viewport().outer_rect) else {
        return;
    };
    let units = ViewportUnits::from_context(ctx);
    let size = units.target_physical_size(
        [outer_rect.width(), outer_rect.height()],
        cursor_monitor.scale_factor,
    );
    send_placement(ctx, units, cursor_monitor.work_area, size);
}

/// Centers the splash at its native logical size multiplied by the cursor
/// monitor's scale in that monitor's work area.
fn place_splash_on_cursor_monitor(
    ctx: &egui::Context,
    cursor_monitor: CursorMonitor,
) -> egui::Pos2 {
    let units = ViewportUnits::from_context(ctx);
    let scale_factor = cursor_monitor.scale_factor;
    let size = rappel_core::Size {
        width: logo::LOGICAL_WIDTH * scale_factor,
        height: logo::LOGICAL_HEIGHT * scale_factor,
    };
    send_placement(ctx, units, cursor_monitor.work_area, size)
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
            pending_selection: None,
            pending_visibility: None,
            pane_split: PaneSplit::default(),
            row_measure: None,
            line_geometry: None,
            image_preview: ImagePreview::default(),
            previous_highlight: HighlightSnapshot::default(),
            scroll_left: false,
            scroll_right_top: false,
            screen: Screen::Normal,
            settings_form,
            header_logo: HeaderLogo::default(),
            capturing_keybind: false,
            open_settings_on_next_summon: false,
            pending_keybind_change: None,
            first_frame: true,
            visibility: Visibility::new(),
            launch_phase: LaunchPhase::Picker,
            pending_shadow_restore: false,
        }
    }

    /// Enters the splash launch phase before the first frame. The timeline
    /// starts on the first painted splash pass; the picker starts hidden and
    /// no viewport command is sent here.
    pub fn begin_splash_launch(&mut self) {
        self.launch_phase = LaunchPhase::Splash(SplashState::new());
        self.first_frame = false;
        self.visibility.request_hide();
    }

    /// True while the root uses the transparent splash clear.
    pub fn uses_transparent_clear(&self) -> bool {
        self.launch_phase.uses_transparent_clear()
    }

    /// The delay to the next splash repaint, while a splash timeline is
    /// running and has not expired.
    pub fn splash_repaint_delay(&self) -> Option<Duration> {
        let LaunchPhase::Splash(state) = &self.launch_phase else {
            return None;
        };
        splash::repaint_delay(state.elapsed()?)
    }

    /// The viewport points of the requested splash top-left, while the splash
    /// has queued placement.
    pub fn splash_placement_target(&self) -> Option<egui::Pos2> {
        let LaunchPhase::Splash(state) = &self.launch_phase else {
            return None;
        };
        state.placement_target
    }

    pub fn settings(&self) -> &Settings {
        self.keeper.values()
    }

    /// Applies the stored interface scale to the egui context. The zoom factor
    /// becomes active at the start of the next pass, so startup applies it
    /// before the first pass begins.
    pub fn apply_interface_scale(&self, ctx: &egui::Context) {
        ctx.set_zoom_factor(zoom_factor(self.keeper.values().interface_scale_percent));
    }

    /// The selected entry's content, staged by Enter or a double click for the
    /// OS adapter.
    pub fn take_pending_write(&mut self) -> Option<CapturedContent> {
        self.pending_selection.as_mut()?.write.take()
    }

    /// The visibility command the executed steps left, for the OS adapter.
    pub fn take_pending_visibility(&mut self) -> Option<VisibilityCommand> {
        self.pending_visibility.take()
    }

    /// A keybind change for the OS adapter to unregister and re-register.
    pub fn take_keybind_change(&mut self) -> Option<KeybindChange> {
        self.pending_keybind_change.take()
    }

    /// Whether the splash ended and the picker's native shadow needs restoring,
    /// consumed once for the OS adapter.
    pub fn take_pending_shadow_restore(&mut self) -> bool {
        std::mem::take(&mut self.pending_shadow_restore)
    }

    /// Reports how registering the saved keybind went. A failure opens settings
    /// with the field marked required while keeping the saved combo for retry.
    /// During the splash launch the failure is recorded and settings opens once
    /// when the picker is first summoned.
    pub fn report_keybind_registration(&mut self, registration: KeybindRegistration) {
        self.keeper.report_registration(registration);
        if registration == KeybindRegistration::Failed {
            if matches!(self.launch_phase, LaunchPhase::Picker) {
                self.open_settings_on_next_summon = false;
                self.open_settings();
            } else {
                self.open_settings_on_next_summon = true;
            }
        } else {
            self.open_settings_on_next_summon = false;
        }
    }

    /// The registered keybind summons the window, leaves settings and enforces
    /// limits for this opening, then restores focus to the filter.
    fn summon(&mut self, ctx: &egui::Context, cursor_monitor: Option<CursorMonitor>) {
        self.close_settings();
        if self.open_settings_on_next_summon {
            self.open_settings_on_next_summon = false;
            self.open_settings();
        }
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
        self.image_preview.clear();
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
            return;
        }
        while let Some(step) = ctx.input_mut(take_zoom_shortcut) {
            self.apply_interface_scale_shortcut(ctx, step);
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
            SettingsEvent::Metadata(visible) => {
                self.apply_setting(ctx, SettingChange::Metadata(visible));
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
            SettingsEvent::RightPaneInventory(visible) => {
                self.apply_setting(ctx, SettingChange::RightPaneInventory(visible));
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
            SettingsEvent::CancelCapture => self.cancel_capture(),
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
        if let Some(percent) = effects.interface_scale_percent {
            ctx.set_zoom_factor(zoom_factor(percent));
        }
        if let Some(error) = effects.save_error {
            tracing::error!("could not persist settings: {error}");
        }
    }

    fn resize_window(&mut self, ctx: &egui::Context, size: WindowSize) {
        self.window_size_watch.expect(size);
        let units = ViewportUnits::from_context(ctx);
        ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(
            units.inner_size_points(size),
        ));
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
        let Some(size) = self.observe_window_size(ctx) else {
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

    fn observe_window_size(&mut self, ctx: &egui::Context) -> Option<WindowSize> {
        let units = ViewportUnits::from_context(ctx);
        let inner = ctx.input(|input| input.viewport().inner_rect);
        let viewport = ctx.viewport_rect().size();
        let inner =
            inner.map(|rect| units.logical_pixels_from_points([rect.width(), rect.height()]));
        let viewport = units.logical_pixels_from_points([viewport.x, viewport.y]);
        self.window_size_watch.observe(inner, viewport)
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
            AppAction::Select => self.begin_selection(None),
            AppAction::Close => self.hide(ctx),
            AppAction::OpenSettings => self.open_settings(),
            AppAction::Zoom(step) => self.apply_interface_scale_shortcut(ctx, step),
            // Focus is already moved by the core classifier and applied below.
            _ => {}
        }
    }

    /// The one Selection path for Enter and double click: stages one write
    /// and waits for its Restore outcome. While a Restore is pending, further
    /// selections are inert, including the double click's highlight move.
    fn begin_selection(&mut self, rank: Option<usize>) {
        if self.pending_selection.is_some() {
            return;
        }
        if let Some(rank) = rank {
            self.picker.highlight_rank(rank);
        }
        let Some(request) = self.picker.request_selection() else {
            return;
        };
        self.pending_selection = Some(PendingSelection {
            write: Some(request.content().clone()),
            request,
        });
    }

    /// Applies one Restore outcome from the clipboard adapter. Without a
    /// pending selection it is ignored; a rejected Restore clears the pending
    /// selection, and an accepted Restore promotes the entry, clears the query
    /// and hides only a still-shown window.
    fn apply_restore_outcome(&mut self, ctx: &egui::Context, outcome: RestoreOutcome) {
        let Some(pending) = self.pending_selection.take() else {
            return;
        };
        match outcome {
            RestoreOutcome::Rejected => {}
            RestoreOutcome::Accepted => {
                if self
                    .picker
                    .complete_selection(&pending.request, outcome, self.now())
                    .is_some()
                {
                    self.query.clear();
                    if !self.is_hidden() {
                        self.hide(ctx);
                    }
                }
            }
        }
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
            PaneEvent::EntryDoubleClicked(rank) => self.begin_selection(Some(rank)),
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

    /// Applies a zoom shortcut on either screen through the same keeper path
    /// as the field, then shows the stored scale in the form.
    fn apply_interface_scale_shortcut(&mut self, ctx: &egui::Context, step: InterfaceScaleStep) {
        let percent = self.keeper.values().next_interface_scale_percent(step);
        self.apply_setting(ctx, SettingChange::InterfaceScalePercent(percent));
        self.settings_form
            .show_interface_scale_percent(self.keeper.values().interface_scale_percent);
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
    /// before eframe acts on the command. Restore outcomes are applied next,
    /// in order, before the frame's captures so a capture after an accepted
    /// Restore stays newest. Then its window events and key routing run.
    /// Captures always land before the window events: a capture in a summon
    /// frame arrives before the window opens, so the summon highlights the
    /// newest entry. On the first frame only, a one-shot summon runs after the
    /// captures and before the window events; it leaves visibility untouched,
    /// so a keybind in that frame still reads against the starting shown
    /// state. The window events are judged against the visibility the frame
    /// started with, and keys in the frame that ends hidden still route as
    /// before.
    pub fn logic(&mut self, ctx: &egui::Context, mut events: FrameEvents) {
        // `apply` consumes the events; the monitor is Copy and a summon step
        // still needs it.
        let cursor_monitor = events.cursor_monitor;
        if events.quit_requested {
            self.quit(ctx);
        }
        for outcome in std::mem::take(&mut events.restore_outcomes) {
            self.apply_restore_outcome(ctx, outcome);
        }
        // Each capture is stamped with its own `now()`, so recencies stay
        // monotonic in the order the clipboard queued them.
        for content in std::mem::take(&mut events.captures) {
            self.picker
                .capture(Capture::from_content(content, self.now()));
        }
        if self.launch_phase.is_splash() {
            self.splash_logic(ctx, &events, cursor_monitor);
            return;
        }
        if matches!(
            self.launch_phase,
            LaunchPhase::Reconciling { landed: false, .. }
        ) {
            self.reconciling_logic(ctx);
            return;
        }
        if let LaunchPhase::Reconciling {
            landed: true,
            summon,
        } = &self.launch_phase
        {
            let summon = *summon;
            self.launch_phase = LaunchPhase::Picker;
            if summon {
                self.visibility.request_show();
                self.carry_out_step(ctx, Step::Summon, cursor_monitor);
                // The frame began hidden and the pending summon consumes it;
                // stale visibility edges must not undo the fresh summon.
                events = FrameEvents::default();
            }
        }
        self.picker_logic(ctx, events, cursor_monitor);
    }

    fn splash_logic(
        &mut self,
        ctx: &egui::Context,
        events: &FrameEvents,
        cursor_monitor: Option<CursorMonitor>,
    ) {
        if events.keybind_pressed || events.tray_clicked {
            self.finish_splash(ctx, SplashEnd::Cancelled);
            return;
        }
        let LaunchPhase::Splash(state) = &mut self.launch_phase else {
            return;
        };
        let settle_placement = state.placement_pending();
        if settle_placement {
            state.settle_placement(cursor_monitor);
        }
        let logo_result = if state.logo.is_none() {
            Some(state.load_logo(ctx))
        } else {
            None
        };
        if let Some(Err(error)) = logo_result {
            tracing::error!("could not load splash logo: {error}");
            self.finish_splash(ctx, SplashEnd::LogoFailed);
            return;
        }
        if settle_placement && let Some(monitor) = cursor_monitor {
            let target = place_splash_on_cursor_monitor(ctx, monitor);
            state.placement_target = Some(target);
        }
        let expired = state.elapsed().is_some_and(splash::is_expired);
        if expired {
            self.finish_splash(ctx, SplashEnd::Expired);
        }
    }

    fn reconciling_logic(&mut self, ctx: &egui::Context) {
        let _ = self.observe_window_size(ctx);
        if !self.window_size_watch.waiting_for_expected_size() {
            let landed = self.window_size_watch.expected_landed();
            // The ending wait does not report what is currently observed;
            // observing once more adopts it as the baseline so the handoff
            // cannot persist the splash geometry as a user resize.
            let _ = self.observe_window_size(ctx);
            let pending_summon = matches!(
                self.launch_phase,
                LaunchPhase::Reconciling { summon: true, .. }
            );
            // A timeout must not show the picker at the splash geometry.
            self.launch_phase = LaunchPhase::Reconciling {
                landed: true,
                summon: landed && pending_summon,
            };
        }
    }

    fn finish_splash(&mut self, ctx: &egui::Context, end: SplashEnd) {
        self.pending_shadow_restore = true;
        self.launch_phase = LaunchPhase::Reconciling {
            landed: false,
            summon: end.summons_picker(),
        };
        self.hide_viewport(ctx);
        self.reconfigure_hidden_picker(ctx);
    }

    fn reconfigure_hidden_picker(&mut self, ctx: &egui::Context) {
        let size = WindowSize {
            width: self.keeper.values().window_width,
            height: self.keeper.values().window_height,
        };
        self.resize_window(ctx, size);
        let min_size = WindowSize {
            width: *WINDOW_WIDTH_RANGE.start(),
            height: *WINDOW_HEIGHT_RANGE.start(),
        };
        let units = ViewportUnits::from_context(ctx);
        ctx.send_viewport_cmd(egui::ViewportCommand::MinInnerSize(
            units.inner_size_points(min_size),
        ));
        ctx.send_viewport_cmd(egui::ViewportCommand::WindowLevel(
            egui::WindowLevel::Normal,
        ));
        self.apply_interface_scale(ctx);
        self.close_settings();
    }

    fn picker_logic(
        &mut self,
        ctx: &egui::Context,
        events: FrameEvents,
        cursor_monitor: Option<CursorMonitor>,
    ) {
        if self.first_frame {
            self.first_frame = false;
            self.apply_interface_scale(ctx);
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
            let routed = ctx.input_mut(|input| input::route(input, &mut self.keyboard, context));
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
        if self.launch_phase.is_splash() {
            self.paint_splash(ui);
            return;
        }
        if matches!(self.launch_phase, LaunchPhase::Reconciling { .. }) {
            return;
        }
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
                            header_logo: &mut self.header_logo,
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

        // The Details pane borrows the Highlighted entry for the frame and
        // prepares only what it paints: its stretched shape when the text is
        // one label, or the visible Logical-line window one line at a time.
        // Nothing survives the frame except the line model — the Entry's line
        // index and each line's measured or estimated height — which bounds
        // the next frame's window and scroll extent.
        let highlighted = layout
            .right_visible
            .then(|| {
                self.picker.highlighted().map(|result| {
                    HighlightedEntry::new(result, self.keeper.values().white_space_hints)
                })
            })
            .flatten();
        if highlighted.is_none() {
            self.line_geometry = None;
        }
        self.image_preview
            .sync(highlighted.as_ref().map(|h| h.entry()), ui.ctx());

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
                                        metadata_visible: self.keeper.values().left_pane_metadata,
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
                                        now,
                                        RightPaneView {
                                            show_gutter: self
                                                .keeper
                                                .values()
                                                .right_pane_line_numbers,
                                            show_inventory: self
                                                .keeper
                                                .values()
                                                .right_pane_inventory,
                                            scroll_to_top: self.scroll_right_top,
                                        },
                                        highlighted.as_ref(),
                                        self.image_preview.display(),
                                        &mut self.line_geometry,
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

    fn paint_splash(&mut self, ui: &mut egui::Ui) {
        let LaunchPhase::Splash(state) = &mut self.launch_phase else {
            return;
        };
        let first_paint = state.started.is_none();
        if first_paint {
            state.start_timeline();
        }
        let elapsed = if first_paint {
            Duration::ZERO
        } else {
            state.elapsed().unwrap_or(Duration::ZERO)
        };
        let opacity = splash::alpha_at(elapsed);
        let rect = egui::Rect::from_min_size(
            ui.max_rect().min,
            egui::vec2(logo::LOGICAL_WIDTH as f32, logo::LOGICAL_HEIGHT as f32),
        );
        if let Some(logo) = &state.logo {
            logo.paint(ui.painter(), rect, opacity);
        }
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
mod tests;
