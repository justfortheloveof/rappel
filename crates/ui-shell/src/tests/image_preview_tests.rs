//! Render tests for the Details pane's image preview.

use std::cell::Cell;
use std::rc::Rc;
use std::sync::Arc;

use eframe::egui::{self, Color32, Event, Rect, TextureId, pos2, vec2};
use rappel_core::{
    Bundle, CapturedContent, ContentFingerprint, Focus, FormatRole, Kind, Representation, Settings,
};

use crate::UiShell;
use crate::image_preview::{
    DecodeLimits, ImageCandidate, ImagePreview, PreviewDecoder, PreviewDisplay, UnavailableReason,
};
use crate::layout::panes_width;
use crate::settings_view::SettingsEvent;
use crate::view::{PANE_INSET, VIEW_ONLY_EXPLANATION};

use super::harness::*;
use super::window_rect;

const IMAGE_DISPLAY: &str = "Image · 2×2 · PNG";

fn content_representation(label: &str, bytes: &[u8]) -> Representation {
    Representation::with_role(
        0,
        label,
        Some(bytes.len() as u64),
        Some(Arc::<[u8]>::from(bytes)),
        FormatRole::Content,
    )
}

fn unretained_representation(label: &str) -> Representation {
    Representation::with_role(0, label, None, None, FormatRole::Content)
}

fn captured(display: &str, kind: Kind, representations: Vec<Representation>) -> CapturedContent {
    CapturedContent::new(
        display,
        kind,
        Bundle::new(representations),
        None,
        ContentFingerprint::of_display_text(display),
    )
}

fn image_content(display: &str, representations: Vec<Representation>) -> CapturedContent {
    captured(display, Kind::Image, representations)
}

fn png_stub() -> Vec<u8> {
    let mut bytes = vec![0u8; 24];
    bytes[0..8].copy_from_slice(&[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A]);
    bytes[8..12].copy_from_slice(&13u32.to_be_bytes());
    bytes[12..16].copy_from_slice(b"IHDR");
    bytes[16..20].copy_from_slice(&1u32.to_be_bytes());
    bytes[20..24].copy_from_slice(&1u32.to_be_bytes());
    bytes
}

fn dib_stub() -> Vec<u8> {
    let mut bytes = vec![0u8; 40];
    bytes[0..4].copy_from_slice(&40u32.to_le_bytes());
    bytes[4..8].copy_from_slice(&1i32.to_le_bytes());
    bytes[8..12].copy_from_slice(&1i32.to_le_bytes());
    bytes[12..14].copy_from_slice(&1u16.to_le_bytes());
    bytes[14..16].copy_from_slice(&24u16.to_le_bytes());
    bytes
}

struct CannedDecoder {
    outcome: Result<[usize; 2], UnavailableReason>,
    calls: Rc<Cell<usize>>,
}

impl PreviewDecoder for CannedDecoder {
    fn decode(
        &mut self,
        _candidate: &ImageCandidate<'_>,
        _limits: DecodeLimits,
    ) -> Result<egui::ColorImage, UnavailableReason> {
        self.calls.set(self.calls.get() + 1);
        self.outcome
            .map(|size| egui::ColorImage::filled(size, Color32::from_rgb(10, 20, 30)))
    }
}

fn preview_with(outcome: Result<[usize; 2], UnavailableReason>) -> (ImagePreview, Rc<Cell<usize>>) {
    let calls = Rc::new(Cell::new(0));
    let decoder = CannedDecoder {
        outcome,
        calls: Rc::clone(&calls),
    };
    (ImagePreview::with_decoder(Box::new(decoder)), calls)
}

fn shell_with_preview_content(
    content: CapturedContent,
    settings: Settings,
    outcome: Result<[usize; 2], UnavailableReason>,
) -> (UiShell, Rc<Cell<usize>>) {
    let mut shell = shell_with_captured_content(content, settings);
    let (preview, calls) = preview_with(outcome);
    shell.image_preview = preview;
    (shell, calls)
}

fn shell_with_preview(
    display: &str,
    representations: Vec<Representation>,
    settings: Settings,
    outcome: Result<[usize; 2], UnavailableReason>,
) -> (UiShell, Rc<Cell<usize>>) {
    shell_with_preview_content(image_content(display, representations), settings, outcome)
}

fn inventory_settings() -> Settings {
    Settings {
        right_pane_inventory: true,
        ..Settings::default()
    }
}

fn textured_rects(frame: &PaintedFrame) -> Vec<&PaintedRect> {
    frame
        .rects
        .iter()
        .filter(|rect| rect.brush.is_some())
        .collect()
}

fn the_painted_image(frame: &PaintedFrame) -> &PaintedRect {
    let images = textured_rects(frame);
    assert_eq!(
        images.len(),
        1,
        "the frame paints {} textured rects, not the one image preview",
        images.len()
    );
    images[0]
}

fn preview_texture_id(shell: &UiShell) -> TextureId {
    match shell.image_preview.display() {
        Some(PreviewDisplay::Image(texture)) => texture.id(),
        Some(PreviewDisplay::Placeholder(reason)) => {
            panic!("the shell exposes an unavailable preview: {reason:?}")
        }
        None => panic!("the shell exposes no preview"),
    }
}

fn text_bottom(text: &PaintedText) -> f32 {
    text.top + galley_height(text)
}

fn details_text_in_window<'a>(
    frame: &'a PaintedFrame,
    shell: &UiShell,
    window: Rect,
    content: &str,
) -> &'a PaintedText {
    let split_x = panes_split_x_in_window(shell, window);
    frame
        .texts
        .iter()
        .find(|text| text.text == content && text.centre.x > split_x)
        .unwrap_or_else(|| panic!("the Details pane paints no text named {content:?}"))
}

#[test]
fn a_ready_image_paints_a_full_texture_rect_inside_the_scroll_clip() {
    let png = png_stub();
    let (mut shell, _) = shell_with_preview(
        IMAGE_DISPLAY,
        vec![content_representation("PNG", &png)],
        Settings::default(),
        Ok([24, 16]),
    );
    let ctx = frame_context();
    let frame = render_frame_shapes(&mut shell, &ctx, Vec::new());

    let display = find_details_text(&frame.texts, &shell, IMAGE_DISPLAY);
    let image = the_painted_image(&frame);
    let brush = image
        .brush
        .as_ref()
        .expect("the image's textured rect carries a brush");
    assert_eq!(
        brush.texture_id,
        preview_texture_id(&shell),
        "the painted texture is not the preview state's texture"
    );
    assert_eq!(
        brush.uv,
        Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)),
        "the image does not cover the full texture"
    );
    assert_eq!(
        image.clip_rect, display.clip_rect,
        "the image does not share the Display text's scroll clip"
    );
    assert!(
        image.clip_rect.contains_rect(image.rect),
        "the image rect {:?} escapes its scroll clip {:?}",
        image.rect,
        image.clip_rect,
    );
}

#[test]
fn the_preview_sits_between_display_text_and_inventory_with_pane_inset_gaps() {
    let png = png_stub();
    let (mut shell, _) = shell_with_preview(
        IMAGE_DISPLAY,
        vec![content_representation("PNG", &png)],
        inventory_settings(),
        Ok([20, 10]),
    );
    let ctx = frame_context();
    let frame = render_frame_shapes(&mut shell, &ctx, Vec::new());

    let display = find_details_text(&frame.texts, &shell, IMAGE_DISPLAY);
    let image = the_painted_image(&frame);
    let inventory = find_details_text(&frame.texts, &shell, "PNG");
    assert!(
        (image.rect.top() - text_bottom(display) - PANE_INSET).abs() <= 0.5,
        "the image at {} is not one pane inset below the Display text ending at {}",
        image.rect.top(),
        text_bottom(display),
    );
    assert!(
        (inventory.top - image.rect.bottom() - PANE_INSET).abs() <= 0.5,
        "the inventory at {} is not one pane inset below the image ending at {}",
        inventory.top,
        image.rect.bottom(),
    );
    assert_eq!(
        image.clip_rect, display.clip_rect,
        "the image is not in the Display text's scroll area"
    );
    assert_eq!(
        inventory.clip_rect, display.clip_rect,
        "the inventory is not in the Display text's scroll area"
    );
}

#[test]
fn a_small_image_keeps_its_native_size_without_upscaling() {
    let dib = dib_stub();
    let (mut shell, _) = shell_with_preview(
        "Image · CF_DIB",
        vec![content_representation("CF_DIB", &dib)],
        Settings::default(),
        Ok([24, 16]),
    );
    let frame = render_frame_shapes(&mut shell, &frame_context(), Vec::new());

    let image = the_painted_image(&frame);
    assert!(
        (image.rect.width() - 24.0).abs() <= 0.01 && (image.rect.height() - 16.0).abs() <= 0.01,
        "the small image painted at {}×{}, not its native 24×16",
        image.rect.width(),
        image.rect.height(),
    );
}

#[test]
fn a_large_image_fits_the_remaining_viewport_height_preserving_aspect_ratio() {
    let png = png_stub();
    let texels = [200usize, 1000usize];
    let windows = [
        window_rect(),
        Rect::from_min_size(pos2(0.0, 0.0), vec2(960.0, 480.0)),
    ];
    for window in windows {
        let (mut shell, _) = shell_with_preview(
            IMAGE_DISPLAY,
            vec![content_representation("PNG", &png)],
            Settings::default(),
            Ok(texels),
        );
        let ctx = frame_context();
        let frame = render_frame_shapes_in_window(window, &mut shell, &ctx, Vec::new());

        let display = details_text_in_window(&frame, &shell, window, IMAGE_DISPLAY);
        let image = the_painted_image(&frame);
        let available_height = image.clip_rect.bottom() - image.rect.top();
        assert!(
            (image.rect.height() - available_height).abs() <= 0.5,
            "in window {window:?}, the image height {} does not fill the remaining viewport height {available_height}",
            image.rect.height(),
        );
        let expected_aspect = texels[0] as f32 / texels[1] as f32;
        let actual_aspect = image.rect.width() / image.rect.height();
        assert!(
            (actual_aspect - expected_aspect).abs() <= 0.001,
            "in window {window:?}, aspect ratio {actual_aspect} differs from {expected_aspect}"
        );
        assert!(
            image.clip_rect.contains_rect(image.rect),
            "in window {window:?}, the image rect {:?} escapes its scroll clip {:?}",
            image.rect,
            image.clip_rect,
        );
        assert!(
            (image.rect.top() - text_bottom(display) - PANE_INSET).abs() <= 0.5,
            "in window {window:?}, the image at {} is not one pane inset below the Display text ending at {}",
            image.rect.top(),
            text_bottom(display),
        );
    }
}

#[test]
fn a_high_dpi_image_uses_one_texel_per_physical_pixel() {
    let png = png_stub();
    let texels = [40usize, 20usize];
    let ppp = 2.0_f32;
    let (mut shell, _) = shell_with_preview(
        IMAGE_DISPLAY,
        vec![content_representation("PNG", &png)],
        Settings::default(),
        Ok(texels),
    );
    let ctx = frame_context();
    let frame = render_frame_shapes_in_window_with_pixels_per_point(
        window_rect(),
        ppp,
        &mut shell,
        &ctx,
        Vec::new(),
    );
    assert_eq!(ctx.pixels_per_point(), ppp);

    let image = the_painted_image(&frame);
    let physical_size = image.rect.size() * ppp;
    assert!(
        (physical_size.x - texels[0] as f32).abs() <= 0.01
            && (physical_size.y - texels[1] as f32).abs() <= 0.01,
        "the image painted at physical size {physical_size:?}, not its {texels:?} texels"
    );
}

#[test]
fn dragging_over_the_image_copies_nothing() {
    let png = png_stub();
    let (mut shell, _) = shell_with_preview(
        IMAGE_DISPLAY,
        vec![content_representation("PNG", &png)],
        Settings::default(),
        Ok([80, 60]),
    );
    let ctx = frame_context();
    let frame = render_frame_shapes(&mut shell, &ctx, Vec::new());
    let image = the_painted_image(&frame).rect;

    let start = pos2(image.left() + 2.0, image.center().y);
    let end = pos2(image.right() - 2.0, image.center().y);
    copied_texts(&mut shell, &ctx, press_at(start));
    copied_texts(&mut shell, &ctx, vec![Event::PointerMoved(end)]);
    copied_texts(&mut shell, &ctx, release_at(end));
    let copied = copied_texts(&mut shell, &ctx, vec![Event::Copy]);
    assert!(
        copied.is_empty(),
        "a drag over the image preview copied {copied:?}"
    );
}

#[test]
fn pressing_the_image_still_emits_pane_pressed() {
    let png = png_stub();
    let (mut shell, _) = shell_with_preview(
        IMAGE_DISPLAY,
        vec![content_representation("PNG", &png)],
        Settings::default(),
        Ok([80, 60]),
    );
    let ctx = frame_context();
    let frame = render_frame_shapes(&mut shell, &ctx, Vec::new());
    let image = the_painted_image(&frame).rect;

    shell.keyboard.handle(
        rappel_core::Key::Tab,
        rappel_core::Modifiers::default(),
        rappel_core::KeyContext {
            has_highlight: true,
        },
    );
    assert_eq!(shell.keyboard.focus(), Focus::Gear);

    render_frame_shapes(&mut shell, &ctx, press_at(image.center()));
    assert_eq!(
        shell.keyboard.focus(),
        Focus::Filter,
        "a primary press on the image did not press the Details pane"
    );
}

#[test]
fn non_image_entries_paint_no_preview_and_no_extra_gap() {
    let png = png_stub();
    for kind in [Kind::Text, Kind::RichText, Kind::Files, Kind::Other] {
        let display = format!("Non-image {kind:?}");
        let content = captured(&display, kind, vec![content_representation("PNG", &png)]);
        let (mut shell, calls) =
            shell_with_preview_content(content, inventory_settings(), Ok([24, 16]));
        let ctx = frame_context();
        let frame = render_frame_shapes(&mut shell, &ctx, Vec::new());

        assert!(
            textured_rects(&frame).is_empty(),
            "Kind {kind:?} painted an image preview"
        );
        assert_eq!(calls.get(), 0, "Kind {kind:?} invoked the image decoder");
        assert!(shell.image_preview.display().is_none());
        let display_text = find_details_text(&frame.texts, &shell, &display);
        let inventory = find_details_text(&frame.texts, &shell, "PNG");
        assert!(
            (inventory.top - text_bottom(display_text) - PANE_INSET).abs() <= 0.5,
            "Kind {kind:?} inserted a preview gap between the Display text and the inventory"
        );
    }
}

#[test]
fn an_image_entry_without_candidates_paints_no_preview_and_no_extra_gap() {
    let zero_bytes = vec![0u8; 1024];
    let content = image_content(
        IMAGE_DISPLAY,
        vec![content_representation("PNG", &zero_bytes)],
    );
    let (mut shell, calls) =
        shell_with_preview_content(content, inventory_settings(), Ok([24, 16]));
    let ctx = frame_context();
    let frame = render_frame_shapes(&mut shell, &ctx, Vec::new());

    assert!(textured_rects(&frame).is_empty());
    assert_eq!(calls.get(), 0);
    assert!(shell.image_preview.display().is_none());
    let display = find_details_text(&frame.texts, &shell, IMAGE_DISPLAY);
    let inventory = find_details_text(&frame.texts, &shell, "PNG");
    assert!(
        (inventory.top - text_bottom(display) - PANE_INSET).abs() <= 0.5,
        "the inventory at {} is not one pane inset below the Display text ending at {}",
        inventory.top,
        text_bottom(display),
    );
}

#[test]
fn a_view_only_image_entry_keeps_its_explanation_without_a_preview() {
    const DISPLAY: &str = "Image · CF_BITMAP";
    let content = image_content(DISPLAY, vec![unretained_representation("CF_BITMAP")]);
    let (mut shell, calls) =
        shell_with_preview_content(content, inventory_settings(), Ok([24, 16]));
    let ctx = frame_context();
    let frame = render_frame_shapes(&mut shell, &ctx, Vec::new());

    assert!(textured_rects(&frame).is_empty());
    assert_eq!(calls.get(), 0);
    let display = find_details_text(&frame.texts, &shell, DISPLAY);
    let inventory = find_details_text(&frame.texts, &shell, "CF_BITMAP");
    let explanation = find_details_text(&frame.texts, &shell, VIEW_ONLY_EXPLANATION);
    assert_eq!(explanation.clip_rect, display.clip_rect);
    assert!(
        (inventory.top - text_bottom(display) - PANE_INSET).abs() <= 0.5,
        "the inventory at {} is not one pane inset below the Display text ending at {}",
        inventory.top,
        text_bottom(display),
    );
    assert!(
        (explanation.top - text_bottom(inventory) - PANE_INSET).abs() <= 0.5,
        "the View-only explanation at {} is not one pane inset below the inventory ending at {}",
        explanation.top,
        text_bottom(inventory),
    );
}

#[test]
fn an_unavailable_preview_paints_no_block_and_no_gap() {
    let png = png_stub();
    for reason in [
        UnavailableReason::DecodeFailed,
        UnavailableReason::LimitRejected,
    ] {
        let (mut shell, calls) = shell_with_preview(
            IMAGE_DISPLAY,
            vec![content_representation("PNG", &png)],
            inventory_settings(),
            Err(reason),
        );
        let ctx = frame_context();
        let frame = render_frame_shapes(&mut shell, &ctx, Vec::new());

        assert_eq!(calls.get(), 1);
        assert!(matches!(
            shell.image_preview.display(),
            Some(PreviewDisplay::Placeholder(stored)) if stored == reason
        ));
        assert!(textured_rects(&frame).is_empty());
        let display = find_details_text(&frame.texts, &shell, IMAGE_DISPLAY);
        let inventory = find_details_text(&frame.texts, &shell, "PNG");
        assert!(
            (inventory.top - text_bottom(display) - PANE_INSET).abs() <= 0.5,
            "an unavailable preview left a gap between the Display text and the inventory"
        );
    }
}

#[test]
fn hiding_the_right_pane_resets_the_preview_and_paints_no_image() {
    let png = png_stub();
    let (mut shell, calls) = shell_with_preview(
        IMAGE_DISPLAY,
        vec![content_representation("PNG", &png)],
        Settings::default(),
        Ok([24, 16]),
    );
    let ctx = frame_context();
    let frame = render_frame_shapes(&mut shell, &ctx, Vec::new());
    assert!(matches!(
        shell.image_preview.display(),
        Some(PreviewDisplay::Image(_))
    ));
    assert_eq!(textured_rects(&frame).len(), 1);
    let initial_calls = calls.get();

    shell.handle_settings_event(
        &ctx,
        SettingsEvent::RightPane(false),
        panes_width(window_rect().width()),
    );
    let frame = render_frame_shapes(&mut shell, &ctx, Vec::new());
    assert!(textured_rects(&frame).is_empty());
    assert!(shell.image_preview.display().is_none());
    assert_eq!(calls.get(), initial_calls);

    shell.handle_settings_event(
        &ctx,
        SettingsEvent::RightPane(true),
        panes_width(window_rect().width()),
    );
    let frame = render_frame_shapes(&mut shell, &ctx, Vec::new());
    assert!(matches!(
        shell.image_preview.display(),
        Some(PreviewDisplay::Image(_))
    ));
    assert_eq!(textured_rects(&frame).len(), 1);
    assert_eq!(calls.get(), initial_calls + 1);
}

#[test]
fn opening_settings_resets_the_preview_and_returning_repaints_it() {
    let png = png_stub();
    let (mut shell, calls) = shell_with_preview(
        IMAGE_DISPLAY,
        vec![content_representation("PNG", &png)],
        Settings::default(),
        Ok([24, 16]),
    );
    let ctx = frame_context();
    let frame = render_frame_shapes(&mut shell, &ctx, Vec::new());
    assert_eq!(textured_rects(&frame).len(), 1);
    let initial_calls = calls.get();

    shell.open_settings();
    let frame = render_frame_shapes(&mut shell, &ctx, Vec::new());
    assert!(textured_rects(&frame).is_empty());
    assert!(shell.image_preview.display().is_none());
    assert_eq!(calls.get(), initial_calls);

    shell.close_settings();
    let frame = render_frame_shapes(&mut shell, &ctx, Vec::new());
    assert!(matches!(
        shell.image_preview.display(),
        Some(PreviewDisplay::Image(_))
    ));
    assert_eq!(textured_rects(&frame).len(), 1);
    assert_eq!(calls.get(), initial_calls + 1);
}
