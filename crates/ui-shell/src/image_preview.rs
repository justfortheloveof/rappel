//! Image preview candidate selection, header preflight and decoding.

use std::io::Cursor;

use eframe::egui;
use image::codecs::bmp::BmpDecoder;
use image::{ImageDecoder, ImageError, ImageFormat, ImageReader};
use rappel_core::{Entry, FormatRole, Kind};

/// The transient cap on a decoded preview's RGBA bytes.
#[allow(dead_code)]
pub(crate) const MAX_PREVIEW_BYTES: u64 = 64 * 1024 * 1024;

const PNG_SIGNATURE: [u8; 8] = [0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A];
const DIB_HEADER_SIZES: [u32; 6] = [12, 40, 52, 56, 108, 124];
const DIBV5_HEADER_SIZE: u32 = 124;

#[allow(dead_code)]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum ImageEncoding {
    Png,
    Dib,
}

#[allow(dead_code)]
pub(crate) struct ImageCandidate<'a> {
    pub(crate) representation_index: usize,
    pub(crate) bytes: &'a [u8],
    pub(crate) encoding: ImageEncoding,
}

#[allow(dead_code)]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct DecodeLimits {
    pub(crate) max_texture_side: usize,
    pub(crate) max_decoded_bytes: u64,
}

#[allow(dead_code)]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum UnavailableReason {
    DecodeFailed,
    LimitRejected,
}

fn image_limits(limits: DecodeLimits) -> image::Limits {
    let max_side = u32::try_from(limits.max_texture_side).unwrap_or(u32::MAX);
    let mut image_limits = image::Limits::default();
    image_limits.max_image_width = Some(max_side);
    image_limits.max_image_height = Some(max_side);
    image_limits.max_alloc = Some(limits.max_decoded_bytes);
    image_limits
}

fn map_image_error(error: ImageError) -> UnavailableReason {
    match error {
        ImageError::Limits(_) => UnavailableReason::LimitRejected,
        _ => UnavailableReason::DecodeFailed,
    }
}

fn decode_png(
    bytes: &[u8],
    limits: image::Limits,
) -> Result<image::DynamicImage, UnavailableReason> {
    let mut reader = ImageReader::with_format(Cursor::new(bytes), ImageFormat::Png);
    reader.limits(limits);
    reader.decode().map_err(map_image_error)
}

fn decode_dib(
    bytes: &[u8],
    limits: image::Limits,
    max_decoded_bytes: u64,
) -> Result<image::DynamicImage, UnavailableReason> {
    let mut decoder =
        BmpDecoder::new_without_file_header(Cursor::new(bytes)).map_err(map_image_error)?;
    decoder.set_limits(limits).map_err(map_image_error)?;
    let total_bytes = decoder.total_bytes();
    if total_bytes > max_decoded_bytes || usize::try_from(total_bytes).is_err() {
        return Err(UnavailableReason::LimitRejected);
    }
    image::DynamicImage::from_decoder(decoder).map_err(map_image_error)
}

#[allow(dead_code)]
pub(crate) fn decode_candidate(
    candidate: &ImageCandidate<'_>,
    limits: DecodeLimits,
) -> Result<egui::ColorImage, UnavailableReason> {
    let Some((width, height)) = header_dimensions(candidate.encoding, candidate.bytes) else {
        return Err(UnavailableReason::DecodeFailed);
    };
    if width as usize > limits.max_texture_side || height as usize > limits.max_texture_side {
        return Err(UnavailableReason::LimitRejected);
    }
    let Some(rgba_bytes) = u64::from(width)
        .checked_mul(u64::from(height))
        .and_then(|pixels| pixels.checked_mul(4))
    else {
        return Err(UnavailableReason::LimitRejected);
    };
    if rgba_bytes > limits.max_decoded_bytes {
        return Err(UnavailableReason::LimitRejected);
    }

    let image_limits = image_limits(limits);
    let decoded = match candidate.encoding {
        ImageEncoding::Png => decode_png(candidate.bytes, image_limits),
        ImageEncoding::Dib => decode_dib(candidate.bytes, image_limits, limits.max_decoded_bytes),
    }?;
    let rgba = decoded.into_rgba8();
    let (width, height) = rgba.dimensions();
    let raw = rgba.into_raw();
    Ok(egui::ColorImage::from_rgba_unmultiplied(
        [width as usize, height as usize],
        &raw,
    ))
}

#[allow(dead_code)]
pub(crate) trait PreviewDecoder {
    fn decode(
        &mut self,
        candidate: &ImageCandidate<'_>,
        limits: DecodeLimits,
    ) -> Result<egui::ColorImage, UnavailableReason>;
}

#[allow(dead_code)]
pub(crate) struct ImageDecoderBackend;

impl PreviewDecoder for ImageDecoderBackend {
    fn decode(
        &mut self,
        candidate: &ImageCandidate<'_>,
        limits: DecodeLimits,
    ) -> Result<egui::ColorImage, UnavailableReason> {
        decode_candidate(candidate, limits)
    }
}

fn dib_header_size(bytes: &[u8]) -> Option<u32> {
    let header: [u8; 4] = bytes.get(..4)?.try_into().ok()?;
    let size = u32::from_le_bytes(header);
    DIB_HEADER_SIZES.contains(&size).then_some(size)
}

fn sniff(bytes: &[u8]) -> Option<ImageEncoding> {
    if bytes.starts_with(&PNG_SIGNATURE) {
        Some(ImageEncoding::Png)
    } else {
        dib_header_size(bytes).map(|_| ImageEncoding::Dib)
    }
}

fn ranking_tier(candidate: &ImageCandidate<'_>) -> u8 {
    match candidate.encoding {
        ImageEncoding::Png => 0,
        ImageEncoding::Dib if dib_header_size(candidate.bytes) == Some(DIBV5_HEADER_SIZE) => 1,
        ImageEncoding::Dib => 2,
    }
}

fn be_u32(bytes: &[u8], offset: usize) -> Option<u32> {
    let raw: [u8; 4] = bytes.get(offset..offset + 4)?.try_into().ok()?;
    Some(u32::from_be_bytes(raw))
}

#[allow(dead_code)]
pub(crate) fn header_dimensions(encoding: ImageEncoding, bytes: &[u8]) -> Option<(u32, u32)> {
    match encoding {
        ImageEncoding::Png => {
            if bytes.len() < 24
                || !bytes.starts_with(&PNG_SIGNATURE)
                || be_u32(bytes, 8) != Some(13)
                || &bytes[12..16] != b"IHDR"
            {
                return None;
            }
            let width = be_u32(bytes, 16)?;
            let height = be_u32(bytes, 20)?;
            (width != 0 && height != 0).then_some((width, height))
        }
        ImageEncoding::Dib => {
            let header_size = dib_header_size(bytes)?;
            if bytes.len() < header_size as usize {
                return None;
            }
            if header_size == 12 {
                let width = u16::from_le_bytes([bytes[4], bytes[5]]);
                let height = u16::from_le_bytes([bytes[6], bytes[7]]);
                return (width != 0 && height != 0)
                    .then_some((u32::from(width), u32::from(height)));
            }
            let width = i32::from_le_bytes(bytes[4..8].try_into().ok()?);
            let height = i32::from_le_bytes(bytes[8..12].try_into().ok()?);
            if width <= 0 {
                return None;
            }
            let width = u32::try_from(width).ok()?;
            let height = height.unsigned_abs();
            (height != 0).then_some((width, height))
        }
    }
}

#[allow(dead_code)]
pub(crate) fn image_candidates(entry: &Entry) -> Vec<ImageCandidate<'_>> {
    if entry.kind() != Kind::Image {
        return Vec::new();
    }
    let mut candidates: Vec<_> = entry
        .bundle()
        .iter()
        .enumerate()
        .filter_map(|(representation_index, representation)| {
            if representation.role() != FormatRole::Content
                || representation.is_process_local_reference()
            {
                return None;
            }
            let bytes: &[u8] = representation.bytes()?;
            if bytes.is_empty() {
                return None;
            }
            let encoding = sniff(bytes)?;
            Some(ImageCandidate {
                representation_index,
                bytes,
                encoding,
            })
        })
        .collect();
    candidates.sort_by_key(ranking_tier);
    candidates
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::time::Duration;

    use eframe::egui;
    use image::{ExtendedColorType, ImageEncoder};
    use rappel_core::{
        Bundle, Capture, CapturedContent, ContentFingerprint, FormatRole, Kind, Picker,
        RecencyTime, Representation, Settings,
    };

    use super::{
        DIB_HEADER_SIZES, DecodeLimits, ImageCandidate, ImageEncoding, MAX_PREVIEW_BYTES,
        PNG_SIGNATURE, UnavailableReason, decode_candidate, header_dimensions, image_candidates,
    };

    fn representative(role: FormatRole, label: &str, bytes: Option<&[u8]>) -> Representation {
        Representation::with_role(
            0,
            label,
            bytes.map(|bytes| bytes.len() as u64),
            bytes.map(Arc::<[u8]>::from),
            role,
        )
    }

    fn content(label: &str, bytes: &[u8]) -> Representation {
        representative(FormatRole::Content, label, Some(bytes))
    }

    fn entry_picker(kind: Kind, display: &str, reps: Vec<Representation>) -> Picker {
        let mut picker = Picker::new(&Settings::default());
        let content = CapturedContent::new(
            display,
            kind,
            Bundle::new(reps),
            None,
            ContentFingerprint::of_display_text(display),
        );
        picker.capture(Capture::from_content(
            content,
            RecencyTime::new(Duration::from_secs(1)),
        ));
        picker
    }

    fn image_picker(display: &str, reps: Vec<Representation>) -> Picker {
        entry_picker(Kind::Image, display, reps)
    }

    fn png_stub() -> Vec<u8> {
        PNG_SIGNATURE.to_vec()
    }

    fn dib_stub(header_size: u32) -> Vec<u8> {
        header_size.to_le_bytes().to_vec()
    }

    fn png_fixture_with(
        width: u32,
        height: u32,
        color_type: ExtendedColorType,
        pixels: &[u8],
    ) -> Vec<u8> {
        let mut bytes = Vec::new();
        image::codecs::png::PngEncoder::new(&mut bytes)
            .write_image(pixels, width, height, color_type)
            .expect("fixture PNG encodes");
        bytes
    }

    fn png_fixture(width: u32, height: u32, rgba: &[u8]) -> Vec<u8> {
        png_fixture_with(width, height, ExtendedColorType::Rgba8, rgba)
    }

    fn dib_fixture(
        header_size: u32,
        width: i32,
        height: i32,
        bpp: u16,
        pixels: &[[u8; 4]],
    ) -> Vec<u8> {
        let mut bytes = dib_header(header_size, width, height, bpp);
        let rows = height.unsigned_abs() as usize;
        let row_pixels = width as usize;
        assert_eq!(pixels.len(), rows * row_pixels);
        let top_down = height < 0;
        let row_bytes = row_pixels * (bpp as usize / 8);
        let stride = row_bytes.div_ceil(4) * 4;
        for output_row in 0..rows {
            let logical_row = if top_down {
                output_row
            } else {
                rows - 1 - output_row
            };
            for pixel in &pixels[logical_row * row_pixels..(logical_row + 1) * row_pixels] {
                match bpp {
                    24 => {
                        bytes.push(pixel[2]);
                        bytes.push(pixel[1]);
                        bytes.push(pixel[0]);
                    }
                    32 => {
                        bytes.push(pixel[2]);
                        bytes.push(pixel[1]);
                        bytes.push(pixel[0]);
                        bytes.push(pixel[3]);
                    }
                    _ => panic!("unsupported fixture bit depth"),
                }
            }
            bytes.resize(bytes.len() + stride - row_bytes, 0);
        }
        bytes
    }

    fn candidate(bytes: &[u8], encoding: ImageEncoding) -> ImageCandidate<'_> {
        ImageCandidate {
            representation_index: 0,
            bytes,
            encoding,
        }
    }

    fn limits(max_texture_side: usize, max_decoded_bytes: u64) -> DecodeLimits {
        DecodeLimits {
            max_texture_side,
            max_decoded_bytes,
        }
    }

    fn failure(result: Result<egui::ColorImage, UnavailableReason>) -> UnavailableReason {
        result
            .map(|_| ())
            .expect_err("candidate should fail to decode")
    }

    fn color(pixel: [u8; 4]) -> egui::Color32 {
        egui::Color32::from_rgba_unmultiplied(pixel[0], pixel[1], pixel[2], pixel[3])
    }

    fn dib_header(header_size: u32, width: i32, height: i32, bpp: u16) -> Vec<u8> {
        let mut bytes = vec![0u8; header_size as usize];
        bytes[0..4].copy_from_slice(&header_size.to_le_bytes());
        if header_size == 12 {
            let width = u16::try_from(width).expect("core width fits u16");
            let height = u16::try_from(height).expect("core height fits u16");
            bytes[4..6].copy_from_slice(&width.to_le_bytes());
            bytes[6..8].copy_from_slice(&height.to_le_bytes());
            bytes[8..10].copy_from_slice(&1u16.to_le_bytes());
            bytes[10..12].copy_from_slice(&bpp.to_le_bytes());
        } else {
            bytes[4..8].copy_from_slice(&width.to_le_bytes());
            bytes[8..12].copy_from_slice(&height.to_le_bytes());
            bytes[12..14].copy_from_slice(&1u16.to_le_bytes());
            bytes[14..16].copy_from_slice(&bpp.to_le_bytes());
        }
        bytes
    }

    #[test]
    fn kind_gate_allows_only_image_entries() {
        let png = png_stub();
        let dib = dib_stub(40);
        for (index, kind) in [Kind::Text, Kind::RichText, Kind::Files, Kind::Other]
            .into_iter()
            .enumerate()
        {
            let picker = entry_picker(
                kind,
                &format!("non-image-{index}"),
                vec![content("PNG", &png), content("DIB", &dib)],
            );
            let entry = picker
                .highlighted()
                .expect("a captured entry is highlighted")
                .entry();
            assert!(
                image_candidates(entry).is_empty(),
                "kind {kind:?} must not yield image candidates"
            );
        }

        let picker = image_picker("image", vec![content("PNG", &png), content("DIB", &dib)]);
        let entry = picker
            .highlighted()
            .expect("a captured entry is highlighted")
            .entry();
        assert_eq!(image_candidates(entry).len(), 2);
    }

    #[test]
    fn candidate_scan_requires_content_role_bytes_and_non_process_local() {
        let png = png_stub();
        let reps = vec![
            content("content", &png),
            representative(FormatRole::Marker, "marker", Some(&png)),
            representative(FormatRole::Context, "context", Some(&png)),
            representative(FormatRole::Denied, "denied", Some(&png)),
            representative(FormatRole::Content, "no-bytes", None),
            representative(FormatRole::Content, "empty", Some(&[])),
            content("local", &png).with_process_local_reference(),
        ];
        let picker = image_picker("scan", reps);
        let entry = picker
            .highlighted()
            .expect("a captured entry is highlighted")
            .entry();
        let candidates = image_candidates(entry);
        assert_eq!(candidates.len(), 1);
        assert_eq!(candidates[0].representation_index, 0);
        assert_eq!(candidates[0].bytes, png.as_slice());
    }

    #[test]
    fn candidate_scan_sniffs_bytes_not_labels() {
        let png = png_stub();
        let dib = dib_stub(40);
        let text = b"ordinary text";
        let picker = image_picker(
            "sniff",
            vec![
                content("Bitmap", &png),
                content("PNG", &dib),
                content("PNG", text),
            ],
        );
        let entry = picker
            .highlighted()
            .expect("a captured entry is highlighted")
            .entry();
        let candidates = image_candidates(entry);
        assert_eq!(candidates.len(), 2);
        assert_eq!(candidates[0].representation_index, 0);
        assert_eq!(candidates[0].encoding, ImageEncoding::Png);
        assert_eq!(candidates[1].representation_index, 1);
        assert_eq!(candidates[1].encoding, ImageEncoding::Dib);
    }

    #[test]
    fn candidates_prefer_png_then_dibv5_then_dib_preserving_order() {
        let png = png_stub();
        let dib40 = dib_stub(40);
        let dib124 = dib_stub(124);
        let picker = image_picker(
            "ranking",
            vec![
                content("dib-40-a", &dib40),
                content("dib-v5-a", &dib124),
                content("png-a", &png),
                content("dib-40-b", &dib40),
                content("dib-v5-b", &dib124),
                content("png-b", &png),
            ],
        );
        let entry = picker
            .highlighted()
            .expect("a captured entry is highlighted")
            .entry();
        let candidates = image_candidates(entry);
        let summary: Vec<_> = candidates
            .iter()
            .map(|candidate| (candidate.representation_index, candidate.encoding))
            .collect();
        assert_eq!(
            summary,
            vec![
                (2, ImageEncoding::Png),
                (5, ImageEncoding::Png),
                (1, ImageEncoding::Dib),
                (4, ImageEncoding::Dib),
                (0, ImageEncoding::Dib),
                (3, ImageEncoding::Dib),
            ]
        );
    }

    #[test]
    fn candidate_indices_match_bundle_positions() {
        let png = png_stub();
        let dib40 = dib_stub(40);
        let dib124 = dib_stub(124);
        let picker = image_picker(
            "indices",
            vec![
                content("text", b"hello"),
                content("dib", &dib40),
                representative(FormatRole::Marker, "marker", Some(&png)),
                content("png", &png),
                representative(FormatRole::Content, "missing", None),
                content("v5", &dib124),
            ],
        );
        let entry = picker
            .highlighted()
            .expect("a captured entry is highlighted")
            .entry();
        let candidates = image_candidates(entry);
        assert_eq!(candidates.len(), 3);
        for (candidate, expected_index) in candidates.iter().zip([3usize, 5, 1]) {
            assert_eq!(candidate.representation_index, expected_index);
            let bundle_bytes = entry
                .bundle()
                .get(expected_index)
                .and_then(|representation| representation.bytes())
                .expect("the candidate representation retained bytes");
            assert_eq!(candidate.bytes, &bundle_bytes[..]);
        }
    }

    #[test]
    fn no_candidates_for_unrecognized_bytes() {
        let short_png = &PNG_SIGNATURE[..7];
        let unrecognized_header = 8u32.to_le_bytes();
        let short_dib = &[40u8, 0, 0];
        let picker = image_picker(
            "unrecognized",
            vec![
                content("gif", b"GIF89a"),
                content("header", &unrecognized_header),
                content("short-png", short_png),
                content("short-dib", short_dib),
            ],
        );
        let entry = picker
            .highlighted()
            .expect("a captured entry is highlighted")
            .entry();
        assert!(image_candidates(entry).is_empty());
    }

    #[test]
    fn header_dimensions_parses_png_and_dib_headers() {
        let png = png_fixture(3, 2, &[0u8; 3 * 2 * 4]);
        assert_eq!(header_dimensions(ImageEncoding::Png, &png), Some((3, 2)));

        for header_size in DIB_HEADER_SIZES {
            let header = dib_header(header_size, 5, 7, 24);
            assert_eq!(
                header_dimensions(ImageEncoding::Dib, &header),
                Some((5, 7)),
                "header size {header_size}"
            );
            if header_size != 12 {
                let top_down = dib_header(header_size, 9, -4, 24);
                assert_eq!(
                    header_dimensions(ImageEncoding::Dib, &top_down),
                    Some((9, 4)),
                    "top-down header size {header_size}"
                );
            }
        }
    }

    #[test]
    fn header_dimensions_rejects_malformed_and_invalid_dimensions() {
        let png = png_fixture(2, 2, &[0u8; 2 * 2 * 4]);
        let mut truncated = png.clone();
        truncated.truncate(23);
        let mut bad_signature = png.clone();
        bad_signature[0] = 0x88;
        let mut bad_length = png.clone();
        bad_length[8..12].copy_from_slice(&12u32.to_be_bytes());
        let mut bad_type = png.clone();
        bad_type[12..16].copy_from_slice(b"IDAT");
        let mut zero_width = png.clone();
        zero_width[16..20].copy_from_slice(&0u32.to_be_bytes());
        let mut zero_height = png.clone();
        zero_height[20..24].copy_from_slice(&0u32.to_be_bytes());

        for bad in [
            &[][..],
            &PNG_SIGNATURE[..],
            &truncated,
            &bad_signature,
            &bad_length,
            &bad_type,
            &zero_width,
            &zero_height,
        ] {
            assert_eq!(header_dimensions(ImageEncoding::Png, bad), None);
        }

        let core = dib_header(12, 4, 5, 24);
        let info = dib_header(40, 4, 5, 24);
        let mut bad_size = info.clone();
        bad_size[0..4].copy_from_slice(&36u32.to_le_bytes());

        let mut core_short = core.clone();
        core_short.truncate(7);
        let mut core_truncated = core.clone();
        core_truncated.truncate(11);
        let mut info_short = info.clone();
        info_short.truncate(11);
        let mut info_truncated = info.clone();
        info_truncated.truncate(12);

        let cases = [
            Vec::new(),
            12u32.to_le_bytes().to_vec(),
            core_short,
            core_truncated,
            info_short,
            info_truncated,
            bad_size,
            dib_header(12, 0, 5, 24),
            dib_header(12, 4, 0, 24),
            dib_header(40, 0, 5, 24),
            dib_header(40, -4, 5, 24),
            dib_header(40, -4, -5, 24),
            dib_header(40, 4, 0, 24),
            dib_header(124, 0, 5, 24),
        ];
        for bad in cases {
            assert_eq!(header_dimensions(ImageEncoding::Dib, &bad), None);
        }
    }

    #[test]
    fn png_rgba_preserves_transparency() {
        let pixels: [[u8; 4]; 4] = [
            [255, 0, 0, 0],
            [0, 255, 0, 64],
            [0, 0, 255, 128],
            [255, 255, 255, 255],
        ];
        let rgba: Vec<u8> = pixels.iter().flatten().copied().collect();
        let png = png_fixture(2, 2, &rgba);
        let image = decode_candidate(&candidate(&png, ImageEncoding::Png), limits(16, 1024))
            .expect("valid RGBA PNG decodes");
        assert_eq!(image.size, [2, 2]);
        assert_eq!(
            image.pixels,
            pixels.into_iter().map(color).collect::<Vec<_>>()
        );
        assert_eq!(image.pixels[0].a(), 0);
        assert_eq!(image.pixels[1].a(), 64);
        assert_eq!(image.pixels[2].a(), 128);
        assert_eq!(image.pixels[3].a(), 255);
    }

    #[test]
    fn dib_decodes_all_supported_header_sizes() {
        let pixels = [
            [255u8, 0, 0, 255],
            [0, 255, 0, 255],
            [0, 0, 255, 255],
            [255, 255, 255, 255],
        ];
        for header_size in DIB_HEADER_SIZES {
            let bytes = dib_fixture(header_size, 2, 2, 24, &pixels);
            let image = decode_candidate(&candidate(&bytes, ImageEncoding::Dib), limits(8, 1024))
                .unwrap_or_else(|reason| panic!("header size {header_size} failed: {reason:?}"));
            assert_eq!(image.size, [2, 2]);
            assert_eq!(
                image.pixels,
                pixels.into_iter().map(color).collect::<Vec<_>>(),
                "header size {header_size}"
            );
        }
    }

    #[test]
    fn dib_decodes_24_and_32_bpp_bottom_up_and_top_down() {
        let pixels = [
            [255u8, 0, 0, 0],
            [0, 255, 0, 0],
            [0, 0, 255, 0],
            [255, 255, 255, 0],
        ];
        let expected: Vec<_> = pixels
            .into_iter()
            .map(|[r, g, b, _]| color([r, g, b, 255]))
            .collect();
        for bpp in [24, 32] {
            for top_down in [false, true] {
                let height = if top_down { -2 } else { 2 };
                let bytes = dib_fixture(40, 2, height, bpp, &pixels);
                let image =
                    decode_candidate(&candidate(&bytes, ImageEncoding::Dib), limits(8, 1024))
                        .unwrap_or_else(|reason| {
                            panic!("{bpp} bpp top_down={top_down} failed: {reason:?}")
                        });
                assert_eq!(image.size, [2, 2]);
                assert_eq!(image.pixels, expected, "{bpp} bpp top_down={top_down}");
            }
        }
    }

    #[test]
    fn dib_32_bpp_bi_rgb_decodes_opaque() {
        let pixels = [[10u8, 20, 30, 0], [40, 50, 60, 1], [70, 80, 90, 255]];
        let bytes = dib_fixture(40, 3, 1, 32, &pixels);
        let image = decode_candidate(&candidate(&bytes, ImageEncoding::Dib), limits(8, 1024))
            .expect("32-bit BI_RGB DIB decodes");
        assert_eq!(image.size, [3, 1]);
        let expected: Vec<_> = pixels
            .into_iter()
            .map(|[r, g, b, _]| egui::Color32::from_rgb(r, g, b))
            .collect();
        assert_eq!(image.pixels, expected);
        assert!(image.pixels.iter().all(|pixel| pixel.a() == 255));
    }

    #[test]
    fn truncated_and_corrupt_candidates_are_decode_failed() {
        let png = png_fixture(2, 2, &[0u8; 2 * 2 * 4]);
        let signature_only = &png[..8];
        let header_only = &png[..24];
        let halfway = &png[..png.len() / 2];
        let mut bad_ihdr_crc = png.clone();
        bad_ihdr_crc[29] ^= 0xff;

        for bytes in [&[][..], signature_only, header_only, halfway, &bad_ihdr_crc] {
            let reason = failure(decode_candidate(
                &candidate(bytes, ImageEncoding::Png),
                limits(16, 1024),
            ));
            assert_eq!(reason, UnavailableReason::DecodeFailed);
        }

        let pixels = [[1u8, 2, 3, 255]; 4];
        let mut truncated_dib = dib_fixture(40, 2, 2, 24, &pixels);
        truncated_dib.truncate(40 + 2);
        let bad_bpp = dib_header(40, 2, 2, 7);
        let negative_width = dib_header(40, -2, 2, 24);
        let zero_width = dib_header(40, 0, 2, 24);
        let mut short_header = dib_header(40, 2, 2, 24);
        short_header.truncate(11);
        let mut truncated_wide = dib_header(40, 70_000, 2, 24);
        truncated_wide.truncate(12);

        for bytes in [
            &[][..],
            &truncated_dib[..],
            &bad_bpp,
            &negative_width,
            &zero_width,
            &short_header,
        ] {
            let reason = failure(decode_candidate(
                &candidate(bytes, ImageEncoding::Dib),
                limits(16, 1024),
            ));
            assert_eq!(reason, UnavailableReason::DecodeFailed);
        }

        for bytes in [&negative_width[..], &zero_width, &short_header] {
            let reason = failure(decode_candidate(
                &candidate(bytes, ImageEncoding::Dib),
                limits(0, 0),
            ));
            assert_eq!(reason, UnavailableReason::DecodeFailed);
        }

        let reason = failure(decode_candidate(
            &candidate(&truncated_wide, ImageEncoding::Dib),
            limits(16_384, MAX_PREVIEW_BYTES),
        ));
        assert_eq!(reason, UnavailableReason::DecodeFailed);
    }

    #[test]
    fn texture_side_and_byte_cap_are_limit_rejected() {
        let png = png_fixture(2, 2, &[0u8; 2 * 2 * 4]);
        let dib = dib_fixture(40, 2, 2, 24, &[[1u8, 2, 3, 255]; 4]);

        for (bytes, encoding) in [
            (&png[..], ImageEncoding::Png),
            (&dib[..], ImageEncoding::Dib),
        ] {
            let candidate = candidate(bytes, encoding);
            assert!(decode_candidate(&candidate, limits(2, 16)).is_ok());
            assert_eq!(
                failure(decode_candidate(&candidate, limits(1, u64::MAX))),
                UnavailableReason::LimitRejected
            );
            assert_eq!(
                failure(decode_candidate(&candidate, limits(2, 15))),
                UnavailableReason::LimitRejected
            );
        }

        let wide = png_fixture(3, 2, &[0u8; 3 * 2 * 4]);
        let tall = png_fixture(2, 3, &[0u8; 2 * 3 * 4]);
        assert_eq!(
            failure(decode_candidate(
                &candidate(&wide, ImageEncoding::Png),
                limits(2, 1024),
            )),
            UnavailableReason::LimitRejected
        );
        assert_eq!(
            failure(decode_candidate(
                &candidate(&tall, ImageEncoding::Png),
                limits(2, 1024),
            )),
            UnavailableReason::LimitRejected
        );

        let mut huge_header = png_fixture(2, 2, &[0u8; 2 * 2 * 4]);
        huge_header[16..20].copy_from_slice(&u32::MAX.to_be_bytes());
        huge_header[20..24].copy_from_slice(&u32::MAX.to_be_bytes());
        assert_eq!(
            failure(decode_candidate(
                &candidate(&huge_header, ImageEncoding::Png),
                limits(usize::MAX, u64::MAX),
            )),
            UnavailableReason::LimitRejected
        );
    }

    #[test]
    fn dib_oversized_dimensions_are_limit_rejected_not_decode_failed() {
        let wide = dib_header(40, 70_000, 2, 24);
        let tall = dib_header(40, 2, -70_000, 24);
        for bytes in [wide, tall] {
            let reason = failure(decode_candidate(
                &candidate(&bytes, ImageEncoding::Dib),
                limits(16_384, MAX_PREVIEW_BYTES),
            ));
            assert_eq!(reason, UnavailableReason::LimitRejected);
        }
    }

    #[test]
    fn png_limits_map_to_limit_rejected() {
        let png = png_fixture_with(1, 1, ExtendedColorType::Rgba16, &[0u8; 8]);
        let candidate = candidate(&png, ImageEncoding::Png);
        let reason = failure(decode_candidate(&candidate, limits(16, 4)));
        assert_eq!(reason, UnavailableReason::LimitRejected);
        assert!(decode_candidate(&candidate, limits(16, MAX_PREVIEW_BYTES)).is_ok());
    }
}
