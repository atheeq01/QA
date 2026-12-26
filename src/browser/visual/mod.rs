use super::{
    BrowserAttachError, OwnedBrowser, classify_cdp_err,
    dom::DomInventory,
    style::{
        ControlBounds, RectBounds, StyleEvidenceError, StyleEvidenceReport, ViewportMetrics,
        parse_box_model_bounds, parse_viewport_metrics,
    },
};
use base64::{Engine as _, engine::general_purpose::STANDARD as BASE64_STANDARD};
use png::{BitDepth, ColorType, Decoder, Encoder};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::HashSet;
use std::fs;
use std::io::Cursor;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

pub const VISUAL_SCHEMA_VERSION: u32 = 1;
pub const MAX_SCREENSHOT_BASE64_BYTES: usize = 4 * 1024 * 1024;
pub const MAX_SCREENSHOT_PNG_BYTES: usize = 3 * 1024 * 1024;
pub const MAX_IMAGE_WIDTH: u32 = 4096;
pub const MAX_IMAGE_HEIGHT: u32 = 4096;
pub const MAX_RGBA_BYTES: usize = 64 * 1024 * 1024;
pub const MAX_OVERLAY_CONTROLS: usize = 32;
pub const MAX_VISUAL_ARTIFACTS: usize = 2;
pub const COORDINATE_UNIT_PHYSICAL_PX: &str = "physical_px";

pub const MASK_RGBA: [u8; 4] = [18, 20, 24, 255];
pub const OVERLAY_BORDER_RGBA: [u8; 4] = [220, 38, 38, 255];
pub const OVERLAY_BADGE_BG_RGBA: [u8; 4] = [220, 38, 38, 255];
pub const OVERLAY_BADGE_FG_RGBA: [u8; 4] = [255, 255, 255, 255];

const VIEWPORT_DIMENSION_TOLERANCE_PX: i64 = 2;
const GEOMETRY_MATCH_TOLERANCE_PX: f64 = 0.5;
const SCALE_MATCH_TOLERANCE: f64 = 0.01;
const MAX_VISUAL_RUN_ID_LEN: usize = 128;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PixelRect {
    pub unit: String,
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OverlayBox {
    pub index: usize,
    pub dom_node_id: i64,
    pub backend_node_id: i64,
    pub tag: String,
    pub role: Option<String>,
    pub test_id: Option<String>,
    pub redacted: bool,
    pub masked: bool,
    pub pixel_rect: PixelRect,
    pub viewport_css_px: RectBounds,
    pub document_css_px: RectBounds,
    pub viewport_physical_px: RectBounds,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VisualEvidenceReport {
    pub schema_version: u32,
    pub frame_id: String,
    pub observation_revision: u64,
    pub screenshot_path: String,
    pub overlay_path: String,
    pub artifact_count: usize,
    pub image_width: u32,
    pub image_height: u32,
    pub viewport_css_width: f64,
    pub viewport_css_height: f64,
    pub device_pixel_ratio: f64,
    pub scroll_x: f64,
    pub scroll_y: f64,
    pub coordinate_unit: String,
    pub redacted_control_count: usize,
    pub boxes: Vec<OverlayBox>,
    pub truncated: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum VisualEvidenceError {
    StaleRevision { expected: u64, actual: u64 },
    WrongFrame { expected: String, actual: String },
    BoundsExceeded(String),
    RedactionUncertain(String),
    Timeout(String),
    Protocol(String),
    Io(String),
}

impl VisualEvidenceError {
    pub fn into_attach_error(self) -> BrowserAttachError {
        match self {
            Self::StaleRevision { expected, actual } => BrowserAttachError::Protocol(format!(
                "stale observation revision: expected {expected}, actual {actual}"
            )),
            Self::WrongFrame { expected, actual } => BrowserAttachError::Protocol(format!(
                "wrong frame: expected '{expected}', actual '{actual}'"
            )),
            Self::BoundsExceeded(msg)
            | Self::RedactionUncertain(msg)
            | Self::Protocol(msg)
            | Self::Io(msg) => BrowserAttachError::Protocol(msg),
            Self::Timeout(msg) => BrowserAttachError::Timeout(msg),
        }
    }
}

pub(crate) fn validate_visual_run_id(run_id: &str) -> Result<(), VisualEvidenceError> {
    if run_id.is_empty() || run_id.len() > MAX_VISUAL_RUN_ID_LEN {
        return Err(VisualEvidenceError::Protocol(format!(
            "visual run_id length must be 1..={MAX_VISUAL_RUN_ID_LEN}"
        )));
    }
    if !run_id
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
    {
        return Err(VisualEvidenceError::Protocol(format!(
            "invalid visual run_id '{run_id}': path separators and traversal are not allowed"
        )));
    }
    Ok(())
}

pub(crate) fn resolve_visual_data_root() -> Result<PathBuf, VisualEvidenceError> {
    let manifest_dir = Path::new(env!("CARGO_MANIFEST_DIR"));
    let canonical_root = fs::canonicalize(manifest_dir).map_err(|err| {
        VisualEvidenceError::Io(format!(
            "failed to canonicalize repository root '{}': {err}",
            manifest_dir.display()
        ))
    })?;
    Ok(canonical_root.join(".qa-data").join("visual"))
}

fn resolve_visual_output_dir(run_id: &str) -> Result<PathBuf, VisualEvidenceError> {
    validate_visual_run_id(run_id)?;
    Ok(resolve_visual_data_root()?.join(run_id))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct ClampedRect {
    x: u32,
    y: u32,
    width: u32,
    height: u32,
}

fn validate_and_clamp_physical_rect(
    rect: &RectBounds,
    img_w: u32,
    img_h: u32,
    is_sensitive: bool,
) -> Result<Option<ClampedRect>, VisualEvidenceError> {
    if !rect.x.is_finite()
        || !rect.y.is_finite()
        || !rect.width.is_finite()
        || !rect.height.is_finite()
    {
        return Err(VisualEvidenceError::RedactionUncertain(
            "non-finite control bounds in visual capture".to_string(),
        ));
    }
    if rect.width <= 0.0 || rect.height <= 0.0 {
        if is_sensitive {
            return Err(VisualEvidenceError::RedactionUncertain(
                "sensitive control has non-positive bounds; cannot prove masking".to_string(),
            ));
        }
        return Ok(None);
    }

    let fw = img_w as f64;
    let fh = img_h as f64;
    let right = rect.x + rect.width;
    let bottom = rect.y + rect.height;

    if right <= 0.0 || bottom <= 0.0 || rect.x >= fw || rect.y >= fh {
        return Ok(None);
    }

    let x0 = (rect.x.floor() as i64).clamp(0, img_w as i64) as u32;
    let y0 = (rect.y.floor() as i64).clamp(0, img_h as i64) as u32;
    let x1 = (right.ceil() as i64).clamp(0, img_w as i64) as u32;
    let y1 = (bottom.ceil() as i64).clamp(0, img_h as i64) as u32;

    if x1 <= x0 || y1 <= y0 {
        if is_sensitive {
            return Err(VisualEvidenceError::RedactionUncertain(
                "sensitive control clamped to empty pixel rect".to_string(),
            ));
        }
        return Ok(None);
    }

    Ok(Some(ClampedRect {
        x: x0,
        y: y0,
        width: x1 - x0,
        height: y1 - y0,
    }))
}

/// Decodes a bounded base64-encoded PNG into an RGBA8 buffer and `(width, height)`.
pub fn decode_bounded_png_base64(
    base64_data: &str,
) -> Result<(u32, u32, Vec<u8>), VisualEvidenceError> {
    if base64_data.is_empty() {
        return Err(VisualEvidenceError::Protocol(
            "empty screenshot base64 payload".to_string(),
        ));
    }
    if base64_data.len() > MAX_SCREENSHOT_BASE64_BYTES {
        return Err(VisualEvidenceError::BoundsExceeded(format!(
            "screenshot base64 length {} exceeds limit {}",
            base64_data.len(),
            MAX_SCREENSHOT_BASE64_BYTES
        )));
    }
    let png_bytes = BASE64_STANDARD.decode(base64_data.trim()).map_err(|err| {
        VisualEvidenceError::Protocol(format!("invalid screenshot base64: {err}"))
    })?;
    decode_bounded_png_bytes(&png_bytes)
}

/// Decodes bounded raw PNG bytes into an RGBA8 buffer and `(width, height)`.
pub fn decode_bounded_png_bytes(
    png_bytes: &[u8],
) -> Result<(u32, u32, Vec<u8>), VisualEvidenceError> {
    if png_bytes.is_empty() {
        return Err(VisualEvidenceError::Protocol(
            "empty PNG byte payload".to_string(),
        ));
    }
    if png_bytes.len() > MAX_SCREENSHOT_PNG_BYTES {
        return Err(VisualEvidenceError::BoundsExceeded(format!(
            "screenshot PNG size {} exceeds limit {}",
            png_bytes.len(),
            MAX_SCREENSHOT_PNG_BYTES
        )));
    }

    let mut decoder = Decoder::new(Cursor::new(png_bytes));
    decoder.set_transformations(png::Transformations::EXPAND | png::Transformations::ALPHA);
    let mut reader = decoder.read_info().map_err(|err| {
        VisualEvidenceError::Protocol(format!("failed to decode PNG info: {err}"))
    })?;

    let info = reader.info();
    let width = info.width;
    let height = info.height;
    if width == 0 || height == 0 {
        return Err(VisualEvidenceError::Protocol(
            "decoded PNG has zero width or height".to_string(),
        ));
    }
    if width > MAX_IMAGE_WIDTH || height > MAX_IMAGE_HEIGHT {
        return Err(VisualEvidenceError::BoundsExceeded(format!(
            "decoded PNG dimensions {width}x{height} exceed limit {MAX_IMAGE_WIDTH}x{MAX_IMAGE_HEIGHT}"
        )));
    }

    let rgba_len = (width as usize)
        .checked_mul(height as usize)
        .and_then(|px| px.checked_mul(4))
        .ok_or_else(|| {
            VisualEvidenceError::BoundsExceeded("PNG buffer size overflow".to_string())
        })?;
    if rgba_len > MAX_RGBA_BYTES {
        return Err(VisualEvidenceError::BoundsExceeded(format!(
            "decoded RGBA buffer {rgba_len} bytes exceeds limit {MAX_RGBA_BYTES}"
        )));
    }

    let buf_size = reader.output_buffer_size();
    if buf_size > MAX_RGBA_BYTES {
        return Err(VisualEvidenceError::BoundsExceeded(format!(
            "PNG output buffer {buf_size} bytes exceeds limit {MAX_RGBA_BYTES}"
        )));
    }

    let mut raw = vec![0_u8; buf_size];
    let frame_info = reader.next_frame(&mut raw).map_err(|err| {
        VisualEvidenceError::Protocol(format!("failed to decode PNG frame: {err}"))
    })?;

    if frame_info.bit_depth != BitDepth::Eight {
        return Err(VisualEvidenceError::Protocol(format!(
            "unsupported PNG bit depth {:?}",
            frame_info.bit_depth
        )));
    }
    let slice = &raw[..frame_info.buffer_size()];
    let rgba = match frame_info.color_type {
        ColorType::Rgba => slice.to_vec(),
        ColorType::Rgb => {
            let mut out = Vec::with_capacity(rgba_len);
            for chunk in slice.as_chunks::<3>().0 {
                out.extend_from_slice(&[chunk[0], chunk[1], chunk[2], 255]);
            }
            out
        }
        other => {
            return Err(VisualEvidenceError::Protocol(format!(
                "unsupported decoded PNG color type {other:?}"
            )));
        }
    };

    if rgba.len() != rgba_len {
        return Err(VisualEvidenceError::Protocol(format!(
            "decoded RGBA length {} does not match expected {rgba_len}",
            rgba.len()
        )));
    }
    Ok((width, height, rgba))
}

fn encode_rgba_png(width: u32, height: u32, rgba: &[u8]) -> Result<Vec<u8>, VisualEvidenceError> {
    let mut out = Vec::new();
    {
        let mut encoder = Encoder::new(&mut out, width, height);
        encoder.set_color(ColorType::Rgba);
        encoder.set_depth(BitDepth::Eight);
        let mut writer = encoder.write_header().map_err(|err| {
            VisualEvidenceError::Protocol(format!("failed to write PNG header: {err}"))
        })?;
        writer.write_image_data(rgba).map_err(|err| {
            VisualEvidenceError::Protocol(format!("failed to encode PNG data: {err}"))
        })?;
    }
    if out.len() > MAX_SCREENSHOT_PNG_BYTES {
        return Err(VisualEvidenceError::BoundsExceeded(format!(
            "encoded PNG size {} exceeds limit {}",
            out.len(),
            MAX_SCREENSHOT_PNG_BYTES
        )));
    }
    Ok(out)
}

fn set_pixel(rgba: &mut [u8], img_w: u32, img_h: u32, x: u32, y: u32, color: [u8; 4]) {
    if x >= img_w || y >= img_h {
        return;
    }
    let idx = ((y as usize) * (img_w as usize) + (x as usize)) * 4;
    rgba[idx..idx + 4].copy_from_slice(&color);
}

fn fill_rect(rgba: &mut [u8], img_w: u32, img_h: u32, rect: ClampedRect, color: [u8; 4]) {
    let x_end = rect.x.saturating_add(rect.width).min(img_w);
    let y_end = rect.y.saturating_add(rect.height).min(img_h);
    for y in rect.y..y_end {
        for x in rect.x..x_end {
            set_pixel(rgba, img_w, img_h, x, y, color);
        }
    }
}

fn verify_rect_masked(
    rgba: &[u8],
    img_w: u32,
    img_h: u32,
    rect: ClampedRect,
    expected: [u8; 4],
) -> Result<(), VisualEvidenceError> {
    let x_end = rect.x.saturating_add(rect.width).min(img_w);
    let y_end = rect.y.saturating_add(rect.height).min(img_h);
    for y in rect.y..y_end {
        for x in rect.x..x_end {
            let idx = ((y as usize) * (img_w as usize) + (x as usize)) * 4;
            if rgba[idx..idx + 4] != expected {
                return Err(VisualEvidenceError::RedactionUncertain(format!(
                    "post-mask verification failed at ({x}, {y})"
                )));
            }
        }
    }
    Ok(())
}

fn draw_rect_border(
    rgba: &mut [u8],
    img_w: u32,
    img_h: u32,
    rect: ClampedRect,
    thickness: u32,
    color: [u8; 4],
) {
    let x_end = rect.x.saturating_add(rect.width).min(img_w);
    let y_end = rect.y.saturating_add(rect.height).min(img_h);
    let t = thickness.max(1);

    for dy in 0..t {
        let top_y = rect.y.saturating_add(dy);
        let bot_y = y_end.saturating_sub(1 + dy);
        if top_y < y_end {
            for x in rect.x..x_end {
                set_pixel(rgba, img_w, img_h, x, top_y, color);
            }
        }
        if bot_y >= rect.y && bot_y < y_end {
            for x in rect.x..x_end {
                set_pixel(rgba, img_w, img_h, x, bot_y, color);
            }
        }
    }

    for dx in 0..t {
        let left_x = rect.x.saturating_add(dx);
        let right_x = x_end.saturating_sub(1 + dx);
        if left_x < x_end {
            for y in rect.y..y_end {
                set_pixel(rgba, img_w, img_h, left_x, y, color);
            }
        }
        if right_x >= rect.x && right_x < x_end {
            for y in rect.y..y_end {
                set_pixel(rgba, img_w, img_h, right_x, y, color);
            }
        }
    }
}

const DIGIT_FONT_3X5: [[u8; 5]; 10] = [
    [0b111, 0b101, 0b101, 0b101, 0b111], // 0
    [0b010, 0b110, 0b010, 0b010, 0b111], // 1
    [0b111, 0b001, 0b111, 0b100, 0b111], // 2
    [0b111, 0b001, 0b111, 0b001, 0b111], // 3
    [0b101, 0b101, 0b111, 0b001, 0b001], // 4
    [0b111, 0b100, 0b111, 0b001, 0b111], // 5
    [0b111, 0b100, 0b111, 0b101, 0b111], // 6
    [0b111, 0b001, 0b001, 0b001, 0b001], // 7
    [0b111, 0b101, 0b111, 0b101, 0b111], // 8
    [0b111, 0b101, 0b111, 0b001, 0b111], // 9
];

fn draw_numbered_badge(rgba: &mut [u8], img_w: u32, img_h: u32, anchor: ClampedRect, index: usize) {
    let label = index.to_string();
    let scale: u32 = 2;
    let glyph_w = 3 * scale;
    let glyph_h = 5 * scale;
    let gap = 2;
    let pad = 3;

    let digits_w = (label.len() as u32) * glyph_w + (label.len().saturating_sub(1) as u32) * gap;
    let badge_w = digits_w + pad * 2;
    let badge_h = glyph_h + pad * 2;

    let badge_x = anchor.x.min(img_w.saturating_sub(badge_w));
    let badge_y = anchor.y.min(img_h.saturating_sub(badge_h));

    fill_rect(
        rgba,
        img_w,
        img_h,
        ClampedRect {
            x: badge_x,
            y: badge_y,
            width: badge_w,
            height: badge_h,
        },
        OVERLAY_BADGE_BG_RGBA,
    );

    let mut cursor_x = badge_x + pad;
    let cursor_y = badge_y + pad;
    for ch in label.bytes() {
        if !ch.is_ascii_digit() {
            continue;
        }
        let glyph = &DIGIT_FONT_3X5[(ch - b'0') as usize];
        for (row_idx, row_bits) in glyph.iter().enumerate() {
            for col_idx in 0..3 {
                if (row_bits >> (2 - col_idx)) & 1 == 1 {
                    for sy in 0..scale {
                        for sx in 0..scale {
                            set_pixel(
                                rgba,
                                img_w,
                                img_h,
                                cursor_x + (col_idx as u32) * scale + sx,
                                cursor_y + (row_idx as u32) * scale + sy,
                                OVERLAY_BADGE_FG_RGBA,
                            );
                        }
                    }
                }
            }
        }
        cursor_x += glyph_w + gap;
    }
}

fn verify_viewport_geometry(
    viewport: &ViewportMetrics,
    img_w: u32,
    img_h: u32,
) -> Result<(), VisualEvidenceError> {
    if !viewport.viewport_width.is_finite()
        || !viewport.viewport_height.is_finite()
        || !viewport.device_pixel_ratio.is_finite()
        || !viewport.scroll_x.is_finite()
        || !viewport.scroll_y.is_finite()
        || viewport.viewport_width <= 0.0
        || viewport.viewport_height <= 0.0
        || viewport.device_pixel_ratio <= 0.0
    {
        return Err(VisualEvidenceError::RedactionUncertain(
            "non-finite or non-positive viewport metrics".to_string(),
        ));
    }

    let expected_w = (viewport.viewport_width * viewport.device_pixel_ratio).round() as i64;
    let expected_h = (viewport.viewport_height * viewport.device_pixel_ratio).round() as i64;
    let scrollbar_slack = (24.0 * viewport.device_pixel_ratio).ceil() as i64;
    let w_diff = img_w as i64 - expected_w;
    let h_diff = img_h as i64 - expected_h;
    let w_ok = (-VIEWPORT_DIMENSION_TOLERANCE_PX..=scrollbar_slack).contains(&w_diff);
    let h_ok = (-VIEWPORT_DIMENSION_TOLERANCE_PX..=scrollbar_slack).contains(&h_diff);
    if !w_ok || !h_ok {
        return Err(VisualEvidenceError::RedactionUncertain(format!(
            "screenshot dimensions {img_w}x{img_h} do not match expected physical viewport {expected_w}x{expected_h}"
        )));
    }
    Ok(())
}

fn verify_sensitive_coverage(
    inventory: &DomInventory,
    style: &StyleEvidenceReport,
) -> Result<(), VisualEvidenceError> {
    if inventory.truncated {
        return Err(VisualEvidenceError::RedactionUncertain(
            "DOM inventory is truncated; cannot prove all sensitive controls are masked"
                .to_string(),
        ));
    }

    let style_redacted_ids: HashSet<i64> = style
        .controls
        .iter()
        .filter(|c| c.redacted)
        .map(|c| c.dom_node_id)
        .collect();

    for ctrl in &inventory.controls {
        if ctrl.redacted && !style_redacted_ids.contains(&ctrl.dom_node_id) {
            return Err(VisualEvidenceError::RedactionUncertain(format!(
                "redacted inventory control dom_node_id={} missing from style evidence; cannot prove masking",
                ctrl.dom_node_id
            )));
        }
    }
    Ok(())
}

/// Masks sensitive control rectangles in-memory, renders a separate numbered overlay PNG,
/// verifies post-mask invariants, and writes both PNGs atomically-or-suppressed to `output_dir`.
pub fn process_and_write_visual_artifacts(
    base64_png: &str,
    inventory: &DomInventory,
    style: &StyleEvidenceReport,
    output_dir: &Path,
) -> Result<VisualEvidenceReport, VisualEvidenceError> {
    verify_sensitive_coverage(inventory, style)?;

    let (img_w, img_h, mut screenshot_rgba) = decode_bounded_png_base64(base64_png)?;
    verify_viewport_geometry(&style.viewport, img_w, img_h)?;

    let mut sensitive_rects: Vec<ClampedRect> = Vec::new();
    let mut overlay_boxes: Vec<OverlayBox> = Vec::new();
    let mut redacted_control_count: usize = 0;

    let truncated = style.truncated || style.controls.len() > MAX_OVERLAY_CONTROLS;
    if truncated {
        let omitted_redacted = style
            .controls
            .iter()
            .skip(MAX_OVERLAY_CONTROLS)
            .any(|c| c.redacted);
        if omitted_redacted {
            return Err(VisualEvidenceError::RedactionUncertain(
                "redacted control truncated beyond overlay limit; cannot prove masking".to_string(),
            ));
        }
    }

    for ctrl in style.controls.iter().take(MAX_OVERLAY_CONTROLS) {
        if ctrl.redacted {
            redacted_control_count += 1;
        }
        let clamped = validate_and_clamp_physical_rect(
            &ctrl.bounds.viewport_physical_px,
            img_w,
            img_h,
            ctrl.redacted,
        )?;
        let Some(pixel_rect) = clamped else {
            continue;
        };

        if ctrl.redacted {
            sensitive_rects.push(pixel_rect);
        }

        let index = overlay_boxes.len() + 1;
        let bounds: &ControlBounds = &ctrl.bounds;
        overlay_boxes.push(OverlayBox {
            index,
            dom_node_id: ctrl.dom_node_id,
            backend_node_id: ctrl.backend_node_id,
            tag: ctrl.tag.clone(),
            role: ctrl.role.clone(),
            test_id: ctrl.test_id.clone(),
            redacted: ctrl.redacted,
            masked: ctrl.redacted,
            pixel_rect: PixelRect {
                unit: COORDINATE_UNIT_PHYSICAL_PX.to_string(),
                x: pixel_rect.x,
                y: pixel_rect.y,
                width: pixel_rect.width,
                height: pixel_rect.height,
            },
            viewport_css_px: bounds.viewport_css_px.clone(),
            document_css_px: bounds.document_css_px.clone(),
            viewport_physical_px: bounds.viewport_physical_px.clone(),
        });
    }

    // 1. Mask every sensitive rectangle in the screenshot buffer before cloning or encoding.
    for &rect in &sensitive_rects {
        fill_rect(&mut screenshot_rgba, img_w, img_h, rect, MASK_RGBA);
    }
    for &rect in &sensitive_rects {
        verify_rect_masked(&screenshot_rgba, img_w, img_h, rect, MASK_RGBA)?;
    }

    // 2. Build the separate overlay buffer from the already-masked screenshot.
    let mut overlay_rgba = screenshot_rgba.clone();
    for obox in &overlay_boxes {
        if obox.redacted {
            continue;
        }
        let rect = ClampedRect {
            x: obox.pixel_rect.x,
            y: obox.pixel_rect.y,
            width: obox.pixel_rect.width,
            height: obox.pixel_rect.height,
        };
        draw_rect_border(
            &mut overlay_rgba,
            img_w,
            img_h,
            rect,
            2,
            OVERLAY_BORDER_RGBA,
        );
        draw_numbered_badge(&mut overlay_rgba, img_w, img_h, rect, obox.index);
    }

    // 3. Re-apply and verify sensitive masks in the overlay buffer so no badge/border can overlap a secret.
    for &rect in &sensitive_rects {
        fill_rect(&mut overlay_rgba, img_w, img_h, rect, MASK_RGBA);
    }
    for &rect in &sensitive_rects {
        verify_rect_masked(&overlay_rgba, img_w, img_h, rect, MASK_RGBA)?;
    }

    // 4. Encode both PNGs in memory before touching disk.
    let screenshot_png = encode_rgba_png(img_w, img_h, &screenshot_rgba)?;
    let overlay_png = encode_rgba_png(img_w, img_h, &overlay_rgba)?;

    // 5. Write both artifacts under output_dir; suppress both if either write fails.
    fs::create_dir_all(output_dir).map_err(|err| {
        VisualEvidenceError::Io(format!(
            "failed to create visual artifact directory '{}': {err}",
            output_dir.display()
        ))
    })?;

    let screenshot_path = output_dir.join("screenshot.png");
    let overlay_path = output_dir.join("overlay.png");

    if let Err(err) = fs::write(&screenshot_path, &screenshot_png) {
        let _ = fs::remove_file(&screenshot_path);
        return Err(VisualEvidenceError::Io(format!(
            "failed to write screenshot '{}': {err}",
            screenshot_path.display()
        )));
    }
    if let Err(err) = fs::write(&overlay_path, &overlay_png) {
        let _ = fs::remove_file(&screenshot_path);
        let _ = fs::remove_file(&overlay_path);
        return Err(VisualEvidenceError::Io(format!(
            "failed to write overlay '{}': {err}",
            overlay_path.display()
        )));
    }

    Ok(VisualEvidenceReport {
        schema_version: VISUAL_SCHEMA_VERSION,
        frame_id: style.frame_id.clone(),
        observation_revision: style.observation_revision,
        screenshot_path: screenshot_path.display().to_string(),
        overlay_path: overlay_path.display().to_string(),
        artifact_count: MAX_VISUAL_ARTIFACTS,
        image_width: img_w,
        image_height: img_h,
        viewport_css_width: style.viewport.viewport_width,
        viewport_css_height: style.viewport.viewport_height,
        device_pixel_ratio: style.viewport.device_pixel_ratio,
        scroll_x: style.viewport.scroll_x,
        scroll_y: style.viewport.scroll_y,
        coordinate_unit: COORDINATE_UNIT_PHYSICAL_PX.to_string(),
        redacted_control_count,
        boxes: overlay_boxes,
        truncated,
    })
}

fn map_style_err(err: StyleEvidenceError) -> VisualEvidenceError {
    match err {
        StyleEvidenceError::StaleRevision { expected, actual } => {
            VisualEvidenceError::StaleRevision { expected, actual }
        }
        StyleEvidenceError::WrongFrame { expected, actual } => {
            VisualEvidenceError::WrongFrame { expected, actual }
        }
        StyleEvidenceError::Timeout(msg) => VisualEvidenceError::Timeout(msg),
        StyleEvidenceError::StaleNode {
            dom_node_id,
            reason,
        } => VisualEvidenceError::RedactionUncertain(format!(
            "stale control dom_node_id={dom_node_id} during post-capture verification: {reason}"
        )),
        StyleEvidenceError::Protocol(msg) => VisualEvidenceError::Protocol(msg),
    }
}

fn map_attach_err(err: BrowserAttachError) -> VisualEvidenceError {
    match err {
        BrowserAttachError::Timeout(t) => VisualEvidenceError::Timeout(t),
        BrowserAttachError::Protocol(p) | BrowserAttachError::WrongTarget(p) => {
            VisualEvidenceError::Protocol(p)
        }
    }
}

fn rect_matches(a: &RectBounds, b: &RectBounds) -> bool {
    (a.x - b.x).abs() <= GEOMETRY_MATCH_TOLERANCE_PX
        && (a.y - b.y).abs() <= GEOMETRY_MATCH_TOLERANCE_PX
        && (a.width - b.width).abs() <= GEOMETRY_MATCH_TOLERANCE_PX
        && (a.height - b.height).abs() <= GEOMETRY_MATCH_TOLERANCE_PX
}

fn viewport_matches(pre: &ViewportMetrics, post: &ViewportMetrics) -> bool {
    (pre.scroll_x - post.scroll_x).abs() <= GEOMETRY_MATCH_TOLERANCE_PX
        && (pre.scroll_y - post.scroll_y).abs() <= GEOMETRY_MATCH_TOLERANCE_PX
        && (pre.viewport_width - post.viewport_width).abs() <= GEOMETRY_MATCH_TOLERANCE_PX
        && (pre.viewport_height - post.viewport_height).abs() <= GEOMETRY_MATCH_TOLERANCE_PX
        && (pre.content_width - post.content_width).abs() <= GEOMETRY_MATCH_TOLERANCE_PX
        && (pre.content_height - post.content_height).abs() <= GEOMETRY_MATCH_TOLERANCE_PX
        && (pre.visual_scale - post.visual_scale).abs() <= SCALE_MATCH_TOLERANCE
}

impl OwnedBrowser {
    fn verify_post_capture_state(
        &mut self,
        inventory: &DomInventory,
        style: &StyleEvidenceReport,
        expected_frame_id: &str,
        expected_revision: u64,
        deadline: Instant,
    ) -> Result<(), VisualEvidenceError> {
        let rem = deadline.saturating_duration_since(Instant::now());
        if rem.is_zero() {
            return Err(VisualEvidenceError::Timeout(
                "visual capture deadline exceeded before post-capture verification".to_string(),
            ));
        }

        // Re-observe DOM inventory to ensure no new/moved/removed sensitive controls appeared.
        let fresh_inv = self.inspect_dom_inventory(rem).map_err(map_attach_err)?;
        if fresh_inv.frame_id != expected_frame_id {
            return Err(VisualEvidenceError::WrongFrame {
                expected: expected_frame_id.to_string(),
                actual: fresh_inv.frame_id,
            });
        }
        if fresh_inv.observation_revision != expected_revision {
            return Err(VisualEvidenceError::StaleRevision {
                expected: expected_revision,
                actual: fresh_inv.observation_revision,
            });
        }
        if fresh_inv.truncated {
            return Err(VisualEvidenceError::RedactionUncertain(
                "post-capture DOM inventory is truncated; cannot prove masking".to_string(),
            ));
        }

        let pre_sensitive: HashSet<i64> = inventory
            .controls
            .iter()
            .filter(|c| c.redacted)
            .map(|c| c.backend_node_id)
            .collect();
        let post_sensitive: HashSet<i64> = fresh_inv
            .controls
            .iter()
            .filter(|c| c.redacted)
            .map(|c| c.backend_node_id)
            .collect();
        if pre_sensitive != post_sensitive {
            return Err(VisualEvidenceError::RedactionUncertain(
                "sensitive control inventory changed between style inspection and screenshot capture"
                    .to_string(),
            ));
        }

        let cdp = self
            .cdp_mut()
            .map_err(|e| VisualEvidenceError::Protocol(format!("{e:?}")))?;

        let frame_tree = cdp
            .send_command("Page.getFrameTree", serde_json::json!({}), deadline)
            .map_err(|m| map_attach_err(classify_cdp_err(m)))?;
        let live_frame_id = frame_tree
            .pointer("/frameTree/frame/id")
            .and_then(|v| v.as_str())
            .filter(|s| !s.is_empty())
            .ok_or_else(|| {
                VisualEvidenceError::Protocol(
                    "missing main frameId in post-capture Page.getFrameTree".to_string(),
                )
            })?;
        if live_frame_id != expected_frame_id {
            return Err(VisualEvidenceError::WrongFrame {
                expected: expected_frame_id.to_string(),
                actual: live_frame_id.to_string(),
            });
        }

        let layout_metrics = cdp
            .send_command("Page.getLayoutMetrics", serde_json::json!({}), deadline)
            .map_err(|m| map_attach_err(classify_cdp_err(m)))?;
        let fresh_viewport =
            parse_viewport_metrics(&layout_metrics, Some(style.viewport.device_pixel_ratio))
                .map_err(map_style_err)?;
        if !viewport_matches(&style.viewport, &fresh_viewport) {
            return Err(VisualEvidenceError::RedactionUncertain(
                "viewport or scroll geometry changed between style inspection and screenshot capture"
                    .to_string(),
            ));
        }

        for ctrl in &style.controls {
            let box_res = cdp
                .send_command(
                    "DOM.getBoxModel",
                    serde_json::json!({ "backendNodeId": ctrl.backend_node_id }),
                    deadline,
                )
                .map_err(|m| {
                    let attach_err = classify_cdp_err(m);
                    match attach_err {
                        BrowserAttachError::Timeout(t) => VisualEvidenceError::Timeout(t),
                        _ => VisualEvidenceError::RedactionUncertain(format!(
                            "failed to re-observe DOM.getBoxModel for backend_node_id={}",
                            ctrl.backend_node_id
                        )),
                    }
                })?;
            let fresh_bounds =
                parse_box_model_bounds(&box_res, &fresh_viewport).map_err(map_style_err)?;
            if !rect_matches(&ctrl.bounds.viewport_css_px, &fresh_bounds.viewport_css_px)
                || !rect_matches(&ctrl.bounds.document_css_px, &fresh_bounds.document_css_px)
                || !rect_matches(
                    &ctrl.bounds.viewport_physical_px,
                    &fresh_bounds.viewport_physical_px,
                )
            {
                return Err(VisualEvidenceError::RedactionUncertain(format!(
                    "control geometry changed for dom_node_id={} between style inspection and screenshot capture",
                    ctrl.dom_node_id
                )));
            }
        }

        Ok(())
    }

    /// Captures a bounded read-only `Page.captureScreenshot` PNG and separate numbered overlay PNG.
    pub fn capture_visual_evidence(
        &mut self,
        run_id: &str,
        inventory: &DomInventory,
        style: &StyleEvidenceReport,
        expected_frame_id: &str,
        expected_revision: u64,
        timeout: Duration,
    ) -> Result<VisualEvidenceReport, VisualEvidenceError> {
        let output_dir = resolve_visual_output_dir(run_id)?;

        let actual_frame = self
            .current_frame_id()
            .ok_or_else(|| {
                VisualEvidenceError::Protocol(
                    "browser is not attached to a verified frame".to_string(),
                )
            })?
            .to_string();
        if actual_frame != expected_frame_id {
            return Err(VisualEvidenceError::WrongFrame {
                expected: expected_frame_id.to_string(),
                actual: actual_frame,
            });
        }
        if style.frame_id != expected_frame_id {
            return Err(VisualEvidenceError::WrongFrame {
                expected: expected_frame_id.to_string(),
                actual: style.frame_id.clone(),
            });
        }

        let actual_rev = self.observation_revision();
        if actual_rev == 0 {
            return Err(VisualEvidenceError::Protocol(
                "observation revision is uninitialized".to_string(),
            ));
        }
        if actual_rev != expected_revision {
            return Err(VisualEvidenceError::StaleRevision {
                expected: expected_revision,
                actual: actual_rev,
            });
        }
        if style.observation_revision != expected_revision {
            return Err(VisualEvidenceError::StaleRevision {
                expected: expected_revision,
                actual: style.observation_revision,
            });
        }

        verify_sensitive_coverage(inventory, style)?;

        let deadline = Instant::now() + timeout;
        let base64_data = {
            let cdp = self
                .cdp_mut()
                .map_err(|e| VisualEvidenceError::Protocol(format!("{e:?}")))?;

            let res: Value = cdp
                .send_command(
                    "Page.captureScreenshot",
                    serde_json::json!({
                        "format": "png",
                        "fromSurface": true
                    }),
                    deadline,
                )
                .map_err(|m| map_attach_err(classify_cdp_err(m)))?;

            res.get("data")
                .and_then(|v| v.as_str())
                .ok_or_else(|| {
                    VisualEvidenceError::Protocol(
                        "missing 'data' field in Page.captureScreenshot response".to_string(),
                    )
                })?
                .to_string()
        };

        self.verify_post_capture_state(
            inventory,
            style,
            expected_frame_id,
            expected_revision,
            deadline,
        )?;

        process_and_write_visual_artifacts(&base64_data, inventory, style, &output_dir)
    }
}

#[cfg(test)]
mod tests;
