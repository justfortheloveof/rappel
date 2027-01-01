//! Render one frame, read the painted shapes and copy commands.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use eframe::egui::{
    AreaState, Color32, CornerRadius, CursorIcon, Event, FontId, LayerId, Modifiers, Order,
    OutputCommand, PointerButton, Pos2, RawInput, Rect, Shape, StrokeKind, TextureId, Vec2,
    ViewportCommand, pos2,
};

use rappel_core::{
    Bundle, Capture, CapturedContent, ContentFingerprint, Focus, Kind, RecencyTime, Representation,
    Settings, SettingsKeeper,
};

use crate::layout::{PANEL_MARGIN, pane_layout, panes_width};
use crate::logo::Logo;
use crate::{UiShell, install_fonts, install_input_options};

use super::{settle_launch, window_rect};

/// One painted text shape: its full text, painted centre, top edge, galley
/// width, effective glyph colour, clip rect, selection highlight, visual row
/// count and elision, for geometry, colour, scroll-containment and selection
/// assertions.
#[derive(Clone, Debug)]
pub(super) struct PaintedText {
    /// The shape's position in the frame's shared paint order across all shape
    /// kinds.
    pub(super) paint_index: usize,
    pub(super) text: String,
    pub(super) centre: Pos2,
    /// The top edge of the galley, in screen coordinates: the top of its
    /// first visual row.
    pub(super) top: f32,
    /// The left edge of the galley, in screen coordinates: where its first
    /// visual row starts.
    pub(super) left: f32,
    pub(super) width: f32,
    pub(super) colour: Color32,
    pub(super) font_id: Option<FontId>,
    /// The clip rect the shape was painted under: a scroll area's viewport
    /// narrows it, so shapes inside one share it.
    pub(super) clip_rect: Rect,
    /// Whether any row mesh carried egui's label-selection background rect.
    /// Label text selection paints its highlight into the row's mesh; this
    /// reads the rendered output rather than the selection state.
    pub(super) selection_highlight: bool,
    /// The colours of the row meshes' glyph vertices, excluding selection
    /// highlight background vertices. Text selection recolours these vertices
    /// to the theme's selection stroke, so they show the painted digit colour.
    pub(super) glyph_colours: Vec<Color32>,
    /// The colours of row-mesh vertices outside glyph ranges, where egui
    /// paints the selection highlight background.
    pub(super) background_colours: Vec<Color32>,
    /// The number of visual rows the galley laid out.
    pub(super) rows: usize,
    /// Whether the galley elided its text at its layout width.
    pub(super) elided: bool,
}

/// Visits every shape the ui's painter painted in paint order, paired with its
/// position in the layer's full shape stream, with grouped shapes visited one
/// by one. Every shape-kind reader uses this same stream position, so indices
/// stay comparable across kinds.
fn for_each_painted_shape(
    ui: &mut eframe::egui::Ui,
    mut visit: impl FnMut(usize, &eframe::egui::epaint::ClippedShape),
) {
    let mut paint_index = 0;
    ui.painter().for_each_shape(|clipped| {
        let mut pending = vec![clipped.clone()];
        while let Some(clipped) = pending.pop() {
            if let Shape::Vec(shapes) = clipped.shape {
                pending.extend(shapes.into_iter().rev().map(|shape| {
                    eframe::egui::epaint::ClippedShape {
                        clip_rect: clipped.clip_rect,
                        shape,
                        transform_after_tessellation: clipped.transform_after_tessellation,
                    }
                }));
                continue;
            }
            visit(paint_index, &clipped);
            paint_index += 1;
        }
    });
}

/// Every text shape the frame painted. The root ui paints into the
/// background layer, so this sees all panel content.
fn painted_texts(ui: &mut eframe::egui::Ui) -> Vec<PaintedText> {
    let mut texts = Vec::new();
    let selection_fill = ui.visuals().selection.bg_fill;
    for_each_painted_shape(ui, |paint_index, clipped| {
        if let Some(text) = painted_text_from_shape(clipped, selection_fill, paint_index) {
            texts.push(text);
        }
    });
    texts
}

/// One painted text shape, read from a clipped shape at `paint_index`.
fn painted_text_from_shape(
    clipped: &eframe::egui::epaint::ClippedShape,
    selection_fill: Color32,
    paint_index: usize,
) -> Option<PaintedText> {
    let Shape::Text(shape) = &clipped.shape else {
        return None;
    };
    let section = shape.galley.job.sections.first();
    // A colour-less RichText paints in the style colour, which the
    // shape carries as its fallback; an explicit colour wins.
    let colour = section
        .map(|section| {
            if section.format.color == Color32::PLACEHOLDER {
                shape.fallback_color
            } else {
                section.format.color
            }
        })
        .unwrap_or(Color32::PLACEHOLDER);
    let font_id = section.map(|section| section.format.font_id.clone());
    // egui's label selection inserts a background rectangle into the
    // selected row's mesh, coloured with the visuals' selection fill.
    // Re-check this against egui's label selection painting when egui
    // is upgraded.
    let selection_highlight = shape.galley.rows.iter().any(|placed| {
        placed
            .row
            .visuals
            .mesh
            .vertices
            .iter()
            .any(|vertex| vertex.color == selection_fill)
    });
    let glyph_colours = glyph_vertex_colours(&shape.galley);
    let background_colours = background_vertex_colours(&shape.galley);
    // The galley rect is shape-local, so the pos translates it.
    let centre = shape.galley.rect.center();
    Some(PaintedText {
        paint_index,
        text: shape.galley.job.text.clone(),
        centre: pos2(shape.pos.x + centre.x, shape.pos.y + centre.y),
        top: shape.pos.y + shape.galley.rect.top(),
        left: shape.pos.x + shape.galley.rect.left(),
        width: shape.galley.size().x,
        colour,
        font_id,
        clip_rect: clipped.clip_rect,
        selection_highlight,
        glyph_colours,
        background_colours,
        rows: shape.galley.rows.len(),
        elided: shape.galley.elided,
    })
}

/// One painted tooltip layer: its text shapes, area rect and whether the
/// layer accepts pointer interaction.
#[derive(Clone, Debug)]
pub(super) struct PaintedTooltip {
    pub(super) texts: Vec<PaintedText>,
    pub(super) rect: Rect,
    pub(super) interactable: bool,
}

/// The tooltip layers painted in this frame.
fn painted_tooltips(ui: &mut eframe::egui::Ui) -> Vec<PaintedTooltip> {
    let ctx = ui.ctx().clone();
    let selection_fill = ui.visuals().selection.bg_fill;
    let layer_ids: Vec<LayerId> = ctx.memory(|memory| {
        memory
            .areas()
            .visible_layer_ids()
            .into_iter()
            .filter(|layer| layer.order == Order::Tooltip)
            .collect()
    });
    let mut tooltips = Vec::new();
    for layer_id in layer_ids {
        let texts = ctx.graphics(|graphics| {
            let mut texts = Vec::new();
            if let Some(list) = graphics.get(layer_id) {
                for (paint_index, clipped) in list.all_entries().enumerate() {
                    if let Some(text) =
                        painted_text_from_shape(clipped, selection_fill, paint_index)
                    {
                        texts.push(text);
                    }
                }
            }
            texts
        });
        if texts.is_empty() {
            continue;
        }
        if let Some(area) = AreaState::load(&ctx, layer_id.id) {
            tooltips.push(PaintedTooltip {
                texts,
                rect: area.rect(),
                interactable: area.interactable,
            });
        }
    }
    tooltips
}

/// The colours of the galley's rendered glyph vertices.
fn glyph_vertex_colours(galley: &eframe::egui::Galley) -> Vec<Color32> {
    galley
        .rows
        .iter()
        .flat_map(|placed| {
            let visuals = &placed.row.visuals;
            visuals.mesh.vertices[visuals.glyph_vertex_range.clone()]
                .iter()
                .map(|vertex| vertex.color)
        })
        .collect()
}

/// The colours of row-mesh vertices outside the glyph ranges, where egui paints
/// selection highlight backgrounds.
fn background_vertex_colours(galley: &eframe::egui::Galley) -> Vec<Color32> {
    galley
        .rows
        .iter()
        .flat_map(|placed| {
            let visuals = &placed.row.visuals;
            visuals
                .mesh
                .vertices
                .iter()
                .enumerate()
                .filter(|(index, _)| !visuals.glyph_vertex_range.contains(index))
                .map(|(_, vertex)| vertex.color)
        })
        .collect()
}

/// The texture brush a painted rect carries, if any.
#[derive(Clone, Debug)]
pub(super) struct PaintedBrush {
    pub(super) texture_id: TextureId,
    pub(super) uv: Rect,
}

/// One painted rect shape: its geometry, corner rounding, fill and outline,
/// for geometry and colour assertions. Unlike the text's galley, a rect
/// shape's rect needs no translation: the app's widgets paint with no
/// post-tessellation transform, so it is already in screen coordinates.
#[derive(Clone, Debug)]
pub(super) struct PaintedRect {
    /// The shape's position in the frame's shared paint order across all shape
    /// kinds.
    pub(super) paint_index: usize,
    pub(super) rect: Rect,
    pub(super) corner_radius: CornerRadius,
    pub(super) fill: Color32,
    pub(super) stroke_width: f32,
    pub(super) stroke_color: Color32,
    pub(super) stroke_kind: StrokeKind,
    pub(super) blur_width: f32,
    pub(super) clip_rect: Rect,
    pub(super) brush: Option<PaintedBrush>,
}

/// Every rect shape the frame painted, in paint order.
fn painted_rects(ui: &mut eframe::egui::Ui) -> Vec<PaintedRect> {
    let mut rects = Vec::new();
    for_each_painted_shape(ui, |paint_index, clipped| {
        if let Shape::Rect(shape) = &clipped.shape {
            rects.push(PaintedRect {
                paint_index,
                rect: shape.rect,
                corner_radius: shape.corner_radius,
                fill: shape.fill,
                stroke_width: shape.stroke.width,
                stroke_color: shape.stroke.color,
                stroke_kind: shape.stroke_kind,
                blur_width: shape.blur_width,
                clip_rect: clipped.clip_rect,
                brush: shape.brush.as_ref().map(|brush| PaintedBrush {
                    texture_id: brush.fill_texture_id,
                    uv: brush.uv,
                }),
            });
        }
    });
    rects
}

/// One painted line segment: its endpoints, stroke width and colour, for
/// divider-line assertions.
#[derive(Clone, Debug)]
pub(super) struct PaintedLineSegment {
    pub(super) points: [Pos2; 2],
    pub(super) stroke_width: f32,
    pub(super) stroke_color: Color32,
}

/// Every line segment shape the frame painted, in paint order.
fn painted_line_segments(ui: &mut eframe::egui::Ui) -> Vec<PaintedLineSegment> {
    let mut lines = Vec::new();
    for_each_painted_shape(ui, |_, clipped| {
        if let Shape::LineSegment { points, stroke } = &clipped.shape {
            lines.push(PaintedLineSegment {
                points: *points,
                stroke_width: stroke.width,
                stroke_color: stroke.color,
            });
        }
    });
    lines
}

/// One painted mesh shape: its texture, the bounding rect of its vertex
/// positions, the bounding rect of its vertex UVs, its vertex colours and its
/// clip rect, for textured-image and Logo assertions.
#[derive(Clone, Debug)]
pub(crate) struct PaintedMesh {
    pub(crate) texture_id: TextureId,
    pub(crate) rect: Rect,
    pub(crate) uv: Rect,
    pub(crate) vertex_colours: Vec<Color32>,
    pub(crate) clip_rect: Rect,
}

/// Every mesh shape the frame painted, in paint order.
pub(crate) fn painted_meshes(ui: &mut eframe::egui::Ui) -> Vec<PaintedMesh> {
    let mut meshes = Vec::new();
    for_each_painted_shape(ui, |_, clipped| {
        if let Shape::Mesh(shape) = &clipped.shape {
            if shape.vertices.is_empty() {
                return;
            }
            let positions: Vec<Pos2> = shape.vertices.iter().map(|vertex| vertex.pos).collect();
            let uvs: Vec<Pos2> = shape.vertices.iter().map(|vertex| vertex.uv).collect();
            meshes.push(PaintedMesh {
                texture_id: shape.texture_id,
                rect: Rect::from_points(&positions),
                uv: Rect::from_points(&uvs),
                vertex_colours: shape.vertices.iter().map(|vertex| vertex.color).collect(),
                clip_rect: clipped.clip_rect,
            });
        }
    });
    meshes
}

/// A Logo whose injected loader records each requested physical size into
/// `requests` and returns a solid image of that size.
pub(crate) fn recording_logo_into(requests: Arc<Mutex<Vec<[u32; 2]>>>) -> Logo {
    Logo::with_loader(move |width, height| {
        requests.lock().unwrap().push([width, height]);
        Ok(eframe::egui::ColorImage::filled(
            [width as usize, height as usize],
            Color32::WHITE,
        ))
    })
}

/// A Logo whose injected loader records each requested physical size and
/// returns a solid image of that size.
pub(crate) fn recording_logo() -> (Logo, Arc<Mutex<Vec<[u32; 2]>>>) {
    let requests = Arc::new(Mutex::new(Vec::new()));
    (recording_logo_into(Arc::clone(&requests)), requests)
}

/// Replaces the shell's splash Logo with the given instance.
pub(crate) fn install_splash_logo(shell: &mut UiShell, logo: Logo) {
    shell.splash_logo = logo;
}

/// Captures tracing events' `message` fields so failure-log assertions can
/// inspect the exact logged messages.
pub(crate) struct RecordingSubscriber {
    messages: Arc<Mutex<Vec<String>>>,
}

impl RecordingSubscriber {
    pub(crate) fn new() -> (Self, Arc<Mutex<Vec<String>>>) {
        let messages = Arc::new(Mutex::new(Vec::new()));
        (
            Self {
                messages: Arc::clone(&messages),
            },
            messages,
        )
    }
}

impl tracing::Subscriber for RecordingSubscriber {
    fn enabled(&self, _metadata: &tracing::Metadata<'_>) -> bool {
        true
    }

    fn new_span(&self, _span: &tracing::span::Attributes<'_>) -> tracing::span::Id {
        tracing::span::Id::from_u64(1)
    }

    fn record(&self, _span: &tracing::span::Id, _values: &tracing::span::Record<'_>) {}

    fn record_follows_from(&self, _span: &tracing::span::Id, _follows: &tracing::span::Id) {}

    fn event(&self, event: &tracing::Event<'_>) {
        struct MessageVisitor(String);
        impl tracing::field::Visit for MessageVisitor {
            fn record_debug(&mut self, field: &tracing::field::Field, value: &dyn std::fmt::Debug) {
                if field.name() == "message" {
                    self.0 = format!("{value:?}");
                }
            }

            fn record_str(&mut self, field: &tracing::field::Field, value: &str) {
                if field.name() == "message" {
                    self.0 = value.to_owned();
                }
            }
        }
        let mut visitor = MessageVisitor(String::new());
        event.record(&mut visitor);
        self.messages.lock().unwrap().push(visitor.0);
    }

    fn enter(&self, _span: &tracing::span::Id) {}

    fn exit(&self, _span: &tracing::span::Id) {}
}

/// One frame's painted shapes: its texts, rects, line segments and meshes, read
/// from the same frame, since the shape assertions read them together, plus
/// the cursor icon the frame emitted.
#[derive(Default)]
pub(super) struct PaintedFrame {
    pub(super) texts: Vec<PaintedText>,
    pub(super) rects: Vec<PaintedRect>,
    pub(super) lines: Vec<PaintedLineSegment>,
    pub(super) meshes: Vec<PaintedMesh>,
    pub(super) tooltips: Vec<PaintedTooltip>,
    pub(super) cursor_icon: CursorIcon,
}

/// A fresh context with the bundled faces, so the gear glyph resolves,
/// and the app's input options, so click qualification matches production.
pub(super) fn frame_context() -> eframe::egui::Context {
    let ctx = eframe::egui::Context::default();
    install_fonts(&ctx);
    install_input_options(&ctx);
    ctx
}

/// Renders one frame of the shell in an 800x600 window carrying the given
/// events, and reports the frame's painted text shapes.
pub(super) fn render_frame(
    shell: &mut UiShell,
    ctx: &eframe::egui::Context,
    events: Vec<Event>,
) -> Vec<PaintedText> {
    render_frame_at_time(shell, ctx, events, None)
}

/// Renders one frame the way production runs a pass: shell logic routes the
/// frame's events, then the shell's UI paints in the same egui pass, so a
/// focus request made while routing is active for the widgets this frame.
pub(super) fn render_frame_with_logic(
    shell: &mut UiShell,
    ctx: &eframe::egui::Context,
    events: Vec<Event>,
) -> Vec<PaintedText> {
    render_frame_with_logic_shapes(shell, ctx, events).texts
}

/// Renders one frame through shell logic and painting, reporting the frame's
/// painted shapes as well.
pub(super) fn render_frame_with_logic_shapes(
    shell: &mut UiShell,
    ctx: &eframe::egui::Context,
    events: Vec<Event>,
) -> PaintedFrame {
    let raw = RawInput {
        screen_rect: Some(window_rect()),
        events,
        time: None,
        ..Default::default()
    };
    run_painted_frame(ctx, raw, |ui| {
        shell.logic(ui.ctx(), crate::FrameEvents::default());
        shell.ui(ui);
    })
}

/// Renders one frame and reports its painted texts and rects together, since
/// the shape assertions read both from the same frame.
pub(super) fn render_frame_shapes(
    shell: &mut UiShell,
    ctx: &eframe::egui::Context,
    events: Vec<Event>,
) -> PaintedFrame {
    render_frame_shapes_in_window(window_rect(), shell, ctx, events)
}

/// Renders idle frames until every hover, press, focus and selection
/// transition has ended, and reports the last one's painted shapes.
pub(super) fn render_settled_shapes(
    shell: &mut UiShell,
    ctx: &eframe::egui::Context,
) -> PaintedFrame {
    for _ in 0..30 {
        render_frame_shapes(shell, ctx, Vec::new());
    }
    render_frame_shapes(shell, ctx, Vec::new())
}

/// Renders one frame in a window of the given size and reports its painted
/// shapes.
pub(super) fn render_frame_shapes_in_window(
    window: Rect,
    shell: &mut UiShell,
    ctx: &eframe::egui::Context,
    events: Vec<Event>,
) -> PaintedFrame {
    render_frame_shapes_in_window_at_time(window, shell, ctx, events, None, None)
}

/// Renders one frame at a given device pixel ratio, supplied through the
/// viewport info, and reports its painted shapes.
pub(super) fn render_frame_shapes_in_window_with_pixels_per_point(
    window: Rect,
    pixels_per_point: f32,
    shell: &mut UiShell,
    ctx: &eframe::egui::Context,
    events: Vec<Event>,
) -> PaintedFrame {
    render_frame_shapes_in_window_at_time(window, shell, ctx, events, None, Some(pixels_per_point))
}

/// Renders one frame at the given clock instant, so a press's hold is
/// measured against a known start. `None` lets egui advance its own clock
/// by `predicted_dt`, as the platform does between frames.
pub(super) fn render_frame_at_time(
    shell: &mut UiShell,
    ctx: &eframe::egui::Context,
    events: Vec<Event>,
    time: Option<f64>,
) -> Vec<PaintedText> {
    render_frame_shapes_at_time(shell, ctx, events, time).texts
}

pub(super) fn render_frame_shapes_at_time(
    shell: &mut UiShell,
    ctx: &eframe::egui::Context,
    events: Vec<Event>,
    time: Option<f64>,
) -> PaintedFrame {
    render_frame_shapes_in_window_at_time(window_rect(), shell, ctx, events, time, None)
}

fn render_frame_shapes_in_window_at_time(
    window: Rect,
    shell: &mut UiShell,
    ctx: &eframe::egui::Context,
    events: Vec<Event>,
    time: Option<f64>,
    pixels_per_point: Option<f32>,
) -> PaintedFrame {
    let mut raw = RawInput {
        screen_rect: Some(window),
        events,
        time,
        ..Default::default()
    };
    if let Some(pixels_per_point) = pixels_per_point
        && let Some(info) = raw.viewports.get_mut(&eframe::egui::ViewportId::ROOT)
    {
        info.native_pixels_per_point = Some(pixels_per_point);
    }
    run_painted_frame(ctx, raw, |ui| {
        shell.ui(ui);
    })
}

/// Runs one egui pass, paints through `paint` and reports the pass's painted
/// shapes with the cursor icon it emitted.
fn run_painted_frame(
    ctx: &eframe::egui::Context,
    raw: RawInput,
    mut paint: impl FnMut(&mut eframe::egui::Ui),
) -> PaintedFrame {
    let mut frame = None;
    let output = ctx.run_ui(raw, |ui| {
        paint(ui);
        frame = Some(snapshot_painted_frame(ui));
    });
    let mut frame = frame.expect("the frame runs one pass");
    frame.cursor_icon = output.platform_output.cursor_icon;
    output.drop_without_applying_deltas();
    frame
}

/// Snapshots the shapes currently painted into `ui`.
fn snapshot_painted_frame(ui: &mut eframe::egui::Ui) -> PaintedFrame {
    PaintedFrame {
        texts: painted_texts(ui),
        rects: painted_rects(ui),
        lines: painted_line_segments(ui),
        meshes: painted_meshes(ui),
        tooltips: painted_tooltips(ui),
        cursor_icon: CursorIcon::Default,
    }
}

pub(super) fn find_text<'a>(texts: &'a [PaintedText], content: &str) -> &'a PaintedText {
    texts
        .iter()
        .find(|text| text.text == content)
        .unwrap_or_else(|| panic!("no painted text named {content:?}"))
}

/// The one painted text named `content` on the History pane side of the
/// panes' split, read from `texts`.
pub(super) fn find_history_text<'a>(
    texts: &'a [PaintedText],
    shell: &UiShell,
    content: &str,
) -> &'a PaintedText {
    let split_x = panes_split_x(shell);
    texts
        .iter()
        .find(|text| text.text == content && text.centre.x < split_x)
        .unwrap_or_else(|| panic!("the History pane paints no text named {content:?}"))
}

/// The one painted text named `content` on the Details pane side of the
/// panes' split, read from `texts`.
pub(super) fn find_details_text<'a>(
    texts: &'a [PaintedText],
    shell: &UiShell,
    content: &str,
) -> &'a PaintedText {
    find_details_texts(texts, shell, content)
        .into_iter()
        .next()
        .unwrap_or_else(|| panic!("the Details pane paints no text named {content:?}"))
}

/// Every painted text named `content` on the Details pane side of the panes'
/// split, in paint order. States repeat, so the inventory's column texts need
/// all matches, not the first.
pub(super) fn find_details_texts<'a>(
    texts: &'a [PaintedText],
    shell: &UiShell,
    content: &str,
) -> Vec<&'a PaintedText> {
    let split_x = panes_split_x(shell);
    texts
        .iter()
        .filter(|text| text.text == content && text.centre.x > split_x)
        .collect()
}

/// The height of a painted galley: its centre sits half its height below its
/// top edge, so twice that offset is the height.
pub(super) fn galley_height(painted: &PaintedText) -> f32 {
    2.0 * (painted.centre.y - painted.top)
}

// Half the 20 px settings row height: a row's painted shapes sit on its
// label's centre line within this distance.
const ROW_HALF_HEIGHT: f32 = 10.0;

/// The y band one settings row paints in: half a row height either side of
/// the row label's centre line.
pub(super) fn row_band(label: &PaintedText) -> (f32, f32) {
    (
        label.centre.y - ROW_HALF_HEIGHT,
        label.centre.y + ROW_HALF_HEIGHT,
    )
}

/// The painted texts whose centre falls in `band`.
pub(super) fn texts_in_band(texts: &[PaintedText], band: (f32, f32)) -> Vec<&PaintedText> {
    texts
        .iter()
        .filter(|text| centre_in_band(text.centre.y, band))
        .collect()
}

/// The painted rects whose centre falls in `band`.
pub(super) fn rects_in_band(rects: &[PaintedRect], band: (f32, f32)) -> Vec<&PaintedRect> {
    rects
        .iter()
        .filter(|rect| centre_in_band(rect.rect.center().y, band))
        .collect()
}

/// The painted rects that lie wholly inside `band`: a row-local shape. A
/// screen-wide background rect can have its centre in a row's band while
/// reaching far past it, so it is not a row shape.
pub(super) fn row_local_rects(rects: &[PaintedRect], band: (f32, f32)) -> Vec<&PaintedRect> {
    rects_in_band(rects, band)
        .into_iter()
        .filter(|rect| rect.rect.top() >= band.0 && rect.rect.bottom() <= band.1)
        .collect()
}

fn centre_in_band(y: f32, band: (f32, f32)) -> bool {
    y > band.0 && y < band.1
}

/// The one painted text shape named `content`, read from a fresh frame.
pub(super) fn painted_text(
    shell: &mut UiShell,
    ctx: &eframe::egui::Context,
    content: &str,
) -> PaintedText {
    find_text(&render_frame(shell, ctx, Vec::new()), content).clone()
}

/// The viewport commands queued on `ctx`.
pub(super) fn viewport_commands(ctx: &eframe::egui::Context) -> Vec<ViewportCommand> {
    ctx.viewport(|viewport| viewport.commands.clone())
}

/// Asserts two vectors agree within a thousandth on each axis.
pub(super) fn assert_vec2_close(actual: Vec2, expected: Vec2) {
    assert!(
        (actual.x - expected.x).abs() < 1e-3 && (actual.y - expected.y).abs() < 1e-3,
        "expected {expected:?}, got {actual:?}"
    );
}

/// Asserts two positions agree within a thousandth on each axis.
pub(super) fn assert_pos2_close(actual: Pos2, expected: Pos2) {
    assert!(
        (actual.x - expected.x).abs() < 1e-3 && (actual.y - expected.y).abs() < 1e-3,
        "expected {expected:?}, got {actual:?}"
    );
}

/// Moves core focus to the gear through the same Tab press the window uses.
pub(super) fn focus_gear(shell: &mut UiShell) {
    shell.keyboard.handle(
        rappel_core::Key::Tab,
        rappel_core::Modifiers::default(),
        rappel_core::KeyContext {
            has_highlight: true,
        },
    );
    assert_eq!(shell.keyboard.focus(), Focus::Gear);
}

/// One Image CapturedContent for the Details pane fixtures, identified by its
/// Display text.
pub(super) fn image_content(
    display: &str,
    representations: Vec<Representation>,
) -> CapturedContent {
    CapturedContent::new(
        display,
        Kind::Image,
        Bundle::new(representations),
        None,
        ContentFingerprint::of_display_text(display),
    )
}

pub(super) fn click_at(pos: Pos2) -> Vec<Event> {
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
pub(super) fn press_at(pos: Pos2) -> Vec<Event> {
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

/// The events of one frame carrying a pointer move to `pos`, the first frame
/// of a hover. egui hit-tests the move against the widgets the previous frame
/// painted, so a settled frame must precede it.
pub(super) fn move_to(pos: Pos2) -> Vec<Event> {
    vec![Event::PointerMoved(pos)]
}

/// The events of one frame carrying a release at `pos`, the last frame of a
/// drag.
pub(super) fn release_at(pos: Pos2) -> Vec<Event> {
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
pub(super) fn copied_texts(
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

/// The x where the left pane ends in `window`, from the shell's own pane
/// geometry, so tests can tell the two panes' painted text apart.
pub(super) fn panes_split_x_in_window(shell: &UiShell, window: Rect) -> f32 {
    PANEL_MARGIN
        + pane_layout(
            panes_width(window.width()),
            shell.keeper.values().left_pane_percent,
        )
        .left
}

/// The x where the left pane ends, from the shell's own pane geometry, so
/// tests can tell the two panes' painted text apart.
pub(super) fn panes_split_x(shell: &UiShell) -> f32 {
    panes_split_x_in_window(shell, window_rect())
}

/// A shell with the one given entry captured and highlighted, under the
/// default settings: white-space hints shown, the Details pane's
/// line-number gutter on, no metadata lines.
pub(super) fn shell_with_marked_entry(text: &str) -> UiShell {
    shell_with_marked_entry_and_settings(text, Settings::default())
}

/// A shell with the one given entry captured and highlighted, under the
/// given settings.
pub(super) fn shell_with_marked_entry_and_settings(text: &str, settings: Settings) -> UiShell {
    shell_with_capture(
        Capture::new(text, RecencyTime::new(Duration::from_secs(1))),
        settings,
    )
}

/// A shell with one Captured content captured and highlighted, under the
/// given settings.
pub(super) fn shell_with_captured_content(content: CapturedContent, settings: Settings) -> UiShell {
    shell_with_capture(
        Capture::from_content(content, RecencyTime::new(Duration::from_secs(1))),
        settings,
    )
}

/// A shell whose Picker holds the one given capture, with that capture
/// highlighted and the one-shot summon already behind it.
fn shell_with_capture(capture: Capture, settings: Settings) -> UiShell {
    let mut shell = UiShell::new(SettingsKeeper::new(settings, None));
    settle_launch(&mut shell);
    shell.picker.capture(capture);
    shell.picker.highlight_rank(0);
    shell
}

/// Two entries and the newest highlighted, with the History pane's
/// metadata line on. The Details pane shows its metadata line whenever an
/// entry is highlighted.
pub(super) fn shell_with_entry_metadata() -> UiShell {
    let settings = Settings {
        left_pane_metadata: true,
        ..Settings::default()
    };
    let mut shell = UiShell::new(SettingsKeeper::new(settings, None));
    settle_launch(&mut shell);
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
