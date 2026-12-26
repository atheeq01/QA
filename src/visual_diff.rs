use png::{BitDepth, ColorType, Decoder, Encoder};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::VecDeque;
use std::fs::{self, File};
use std::io::{Cursor, Read};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

pub const MAX_DIFF_IMAGE_WIDTH: u32 = 4096;
pub const MAX_DIFF_IMAGE_HEIGHT: u32 = 4096;
pub const MAX_DIFF_PNG_BYTES: usize = 32 * 1024 * 1024;
pub const MAX_DIFF_RGBA_BYTES: usize =
    (MAX_DIFF_IMAGE_WIDTH as usize) * (MAX_DIFF_IMAGE_HEIGHT as usize) * 4;
pub const GRID_CELL_PX: u32 = 16;
pub const MAX_DIFF_REGIONS: usize = 32;

pub const DIFF_CHANGED_RGBA: [u8; 4] = [255, 0, 128, 255];
pub const DIFF_REGION_BORDER_RGBA: [u8; 4] = [255, 0, 0, 255];

static LAST_DIFF_EPOCH_MS: AtomicU64 = AtomicU64::new(0);

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct VisualDiffOptions {
    pub channel_tolerance: u8,
    pub fail_threshold_pct: f64,
    pub write_diff_png: bool,
}

impl Default for VisualDiffOptions {
    fn default() -> Self {
        Self {
            channel_tolerance: 8,
            fail_threshold_pct: 0.5,
            write_diff_png: true,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DiffRegion {
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
    pub changed_pixels: u64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct VisualDiffReport {
    pub passed: bool,
    pub dimensions_match: bool,
    pub baseline_width: u32,
    pub baseline_height: u32,
    pub current_width: u32,
    pub current_height: u32,
    pub total_pixels: u64,
    pub changed_pixels: u64,
    pub mismatch_pct: f64,
    pub threshold_pct: f64,
    pub regions: Vec<DiffRegion>,
    pub diff_png_path: Option<String>,
    pub baseline_sha256: String,
    pub current_sha256: String,
}

#[derive(Debug, Clone, Copy)]
struct CellStats {
    changed: u64,
    min_x: u32,
    min_y: u32,
    max_x: u32,
    max_y: u32,
}

pub fn compare_png_files(
    baseline: &Path,
    current: &Path,
    opts: &VisualDiffOptions,
) -> Result<VisualDiffReport, String> {
    let baseline_bytes = read_bounded_png_file(baseline, "baseline")?;
    let current_bytes = read_bounded_png_file(current, "current")?;
    compare_png_bytes(&baseline_bytes, &current_bytes, opts, None)
}

pub fn compare_png_bytes(
    baseline_bytes: &[u8],
    current_bytes: &[u8],
    opts: &VisualDiffOptions,
    diff_out_path: Option<&Path>,
) -> Result<VisualDiffReport, String> {
    validate_options(opts)?;

    let baseline_sha256 = sha256_hex(baseline_bytes);
    let current_sha256 = sha256_hex(current_bytes);

    let (base_w, base_h, base_rgba) = decode_png_to_rgba(baseline_bytes, "baseline")?;
    let (curr_w, curr_h, curr_rgba) = decode_png_to_rgba(current_bytes, "current")?;

    if base_w != curr_w || base_h != curr_h {
        let base_px = u64::from(base_w) * u64::from(base_h);
        let curr_px = u64::from(curr_w) * u64::from(curr_h);
        let total_pixels = base_px.max(curr_px);
        return Ok(VisualDiffReport {
            passed: false,
            dimensions_match: false,
            baseline_width: base_w,
            baseline_height: base_h,
            current_width: curr_w,
            current_height: curr_h,
            total_pixels,
            changed_pixels: total_pixels,
            mismatch_pct: 100.0,
            threshold_pct: opts.fail_threshold_pct,
            regions: Vec::new(),
            diff_png_path: None,
            baseline_sha256,
            current_sha256,
        });
    }

    let width = base_w;
    let height = base_h;
    let total_pixels = u64::from(width) * u64::from(height);
    let grid_cols = width.div_ceil(GRID_CELL_PX) as usize;
    let grid_rows = height.div_ceil(GRID_CELL_PX) as usize;
    let mut cells: Vec<Option<CellStats>> = vec![None; grid_cols * grid_rows];
    let mut diff_rgba = if opts.write_diff_png {
        vec![0_u8; base_rgba.len()]
    } else {
        Vec::new()
    };

    let mut changed_pixels: u64 = 0;
    let tol = opts.channel_tolerance;

    for y in 0..height {
        let row_offset = (y as usize) * (width as usize);
        let cy = (y / GRID_CELL_PX) as usize;
        for x in 0..width {
            let px_idx = (row_offset + (x as usize)) * 4;
            let b0 = &base_rgba[px_idx..px_idx + 4];
            let c0 = &curr_rgba[px_idx..px_idx + 4];
            let is_diff = b0[0].abs_diff(c0[0]) > tol
                || b0[1].abs_diff(c0[1]) > tol
                || b0[2].abs_diff(c0[2]) > tol
                || b0[3].abs_diff(c0[3]) > tol;

            if is_diff {
                changed_pixels += 1;
                let cx = (x / GRID_CELL_PX) as usize;
                let cell_idx = cy * grid_cols + cx;
                match &mut cells[cell_idx] {
                    Some(stats) => {
                        stats.changed += 1;
                        stats.min_x = stats.min_x.min(x);
                        stats.min_y = stats.min_y.min(y);
                        stats.max_x = stats.max_x.max(x);
                        stats.max_y = stats.max_y.max(y);
                    }
                    slot @ None => {
                        *slot = Some(CellStats {
                            changed: 1,
                            min_x: x,
                            min_y: y,
                            max_x: x,
                            max_y: y,
                        });
                    }
                }
                if opts.write_diff_png {
                    diff_rgba[px_idx..px_idx + 4].copy_from_slice(&DIFF_CHANGED_RGBA);
                }
            } else if opts.write_diff_png {
                let luma =
                    ((77 * u32::from(b0[0]) + 150 * u32::from(b0[1]) + 29 * u32::from(b0[2])) >> 8)
                        as u8;
                let dimmed = (luma / 3).saturating_add(20);
                diff_rgba[px_idx..px_idx + 4].copy_from_slice(&[dimmed, dimmed, dimmed, 255]);
            }
        }
    }

    let regions = cluster_diff_regions(&cells, grid_cols, grid_rows);

    let raw_mismatch_pct = if total_pixels == 0 {
        0.0
    } else {
        (changed_pixels as f64 / total_pixels as f64) * 100.0
    };
    let passed = if opts.fail_threshold_pct <= 0.0 {
        changed_pixels == 0
    } else {
        raw_mismatch_pct <= opts.fail_threshold_pct
    };
    let mismatch_pct = (raw_mismatch_pct * 1_000_000.0).round() / 1_000_000.0;

    let diff_png_path = if opts.write_diff_png {
        for region in &regions {
            draw_region_border(&mut diff_rgba, width, height, region);
        }
        let encoded = encode_rgba_png(width, height, &diff_rgba)?;
        let out_path = match diff_out_path {
            Some(p) => p.to_path_buf(),
            None => next_default_diff_path()?,
        };
        if let Some(parent) = out_path.parent()
            && !parent.as_os_str().is_empty()
        {
            fs::create_dir_all(parent).map_err(|err| {
                format!(
                    "failed to create visual diff directory '{}': {err}",
                    parent.display()
                )
            })?;
        }
        crate::cli::write_atomic_bytes(&out_path, &encoded)?;
        Some(out_path.display().to_string())
    } else {
        None
    };

    Ok(VisualDiffReport {
        passed,
        dimensions_match: true,
        baseline_width: width,
        baseline_height: height,
        current_width: width,
        current_height: height,
        total_pixels,
        changed_pixels,
        mismatch_pct,
        threshold_pct: opts.fail_threshold_pct,
        regions,
        diff_png_path,
        baseline_sha256,
        current_sha256,
    })
}

fn validate_options(opts: &VisualDiffOptions) -> Result<(), String> {
    if !opts.fail_threshold_pct.is_finite() || !(0.0..=100.0).contains(&opts.fail_threshold_pct) {
        return Err(format!(
            "fail_threshold_pct ({}) must be a finite percentage in 0.0..=100.0",
            opts.fail_threshold_pct
        ));
    }
    Ok(())
}

fn read_bounded_png_file(path: &Path, label: &str) -> Result<Vec<u8>, String> {
    let file = File::open(path)
        .map_err(|err| format!("failed to open {label} PNG '{}': {err}", path.display()))?;
    let meta = file
        .metadata()
        .map_err(|err| format!("failed to stat {label} PNG '{}': {err}", path.display()))?;
    if meta.len() == 0 {
        return Err(format!("{label} PNG '{}' is empty", path.display()));
    }
    if meta.len() > MAX_DIFF_PNG_BYTES as u64 {
        return Err(format!(
            "{label} PNG '{}' size ({} bytes) exceeds 32 MiB limit",
            path.display(),
            meta.len()
        ));
    }
    let mut buf = Vec::with_capacity(meta.len() as usize);
    file.take((MAX_DIFF_PNG_BYTES + 1) as u64)
        .read_to_end(&mut buf)
        .map_err(|err| format!("failed reading {label} PNG '{}': {err}", path.display()))?;
    if buf.len() > MAX_DIFF_PNG_BYTES {
        return Err(format!(
            "{label} PNG '{}' exceeds 32 MiB limit",
            path.display()
        ));
    }
    Ok(buf)
}

fn decode_png_to_rgba(png_bytes: &[u8], label: &str) -> Result<(u32, u32, Vec<u8>), String> {
    if png_bytes.is_empty() {
        return Err(format!("{label} PNG payload is empty"));
    }
    if png_bytes.len() > MAX_DIFF_PNG_BYTES {
        return Err(format!(
            "{label} PNG payload ({} bytes) exceeds 32 MiB limit ({MAX_DIFF_PNG_BYTES})",
            png_bytes.len()
        ));
    }

    let mut decoder = Decoder::new(Cursor::new(png_bytes));
    decoder.set_transformations(png::Transformations::EXPAND | png::Transformations::STRIP_16);
    let mut reader = decoder
        .read_info()
        .map_err(|err| format!("failed to decode {label} PNG header: {err}"))?;

    let (width, height) = {
        let info = reader.info();
        (info.width, info.height)
    };
    if width == 0 || height == 0 {
        return Err(format!("{label} PNG has zero width or height"));
    }
    if width > MAX_DIFF_IMAGE_WIDTH || height > MAX_DIFF_IMAGE_HEIGHT {
        return Err(format!(
            "{label} PNG dimensions {width}x{height} exceed maximum {MAX_DIFF_IMAGE_WIDTH}x{MAX_DIFF_IMAGE_HEIGHT}"
        ));
    }

    let expected_rgba_len = (width as usize)
        .checked_mul(height as usize)
        .and_then(|px| px.checked_mul(4))
        .ok_or_else(|| format!("{label} PNG dimensions overflow RGBA buffer size"))?;
    if expected_rgba_len > MAX_DIFF_RGBA_BYTES {
        return Err(format!(
            "{label} PNG RGBA buffer ({expected_rgba_len} bytes) exceeds limit"
        ));
    }

    let out_buf_size = reader.output_buffer_size();
    if out_buf_size > MAX_DIFF_RGBA_BYTES {
        return Err(format!(
            "{label} PNG decode buffer ({out_buf_size} bytes) exceeds limit"
        ));
    }

    let mut raw = vec![0_u8; out_buf_size];
    let frame_info = reader
        .next_frame(&mut raw)
        .map_err(|err| format!("failed to decode {label} PNG frame: {err}"))?;
    if frame_info.bit_depth != BitDepth::Eight {
        return Err(format!(
            "unsupported {label} PNG bit depth {:?}",
            frame_info.bit_depth
        ));
    }

    let slice = &raw[..frame_info.buffer_size()];
    let rgba = match frame_info.color_type {
        ColorType::Rgba => slice.to_vec(),
        ColorType::Rgb => {
            let mut out = Vec::with_capacity(expected_rgba_len);
            for &[r, g, b] in slice.as_chunks::<3>().0 {
                out.extend_from_slice(&[r, g, b, 255]);
            }
            out
        }
        ColorType::Grayscale => {
            let mut out = Vec::with_capacity(expected_rgba_len);
            for &g in slice {
                out.extend_from_slice(&[g, g, g, 255]);
            }
            out
        }
        ColorType::GrayscaleAlpha => {
            let mut out = Vec::with_capacity(expected_rgba_len);
            for &[g, a] in slice.as_chunks::<2>().0 {
                out.extend_from_slice(&[g, g, g, a]);
            }
            out
        }
        other => {
            return Err(format!("unsupported {label} PNG color type {other:?}"));
        }
    };

    if rgba.len() != expected_rgba_len {
        return Err(format!(
            "decoded {label} RGBA length {} does not match expected {expected_rgba_len}",
            rgba.len()
        ));
    }
    Ok((width, height, rgba))
}

fn encode_rgba_png(width: u32, height: u32, rgba: &[u8]) -> Result<Vec<u8>, String> {
    let mut out = Vec::new();
    {
        let mut encoder = Encoder::new(&mut out, width, height);
        encoder.set_color(ColorType::Rgba);
        encoder.set_depth(BitDepth::Eight);
        let mut writer = encoder
            .write_header()
            .map_err(|err| format!("failed writing diff PNG header: {err}"))?;
        writer
            .write_image_data(rgba)
            .map_err(|err| format!("failed encoding diff PNG image data: {err}"))?;
    }
    Ok(out)
}

fn cluster_diff_regions(
    cells: &[Option<CellStats>],
    grid_cols: usize,
    grid_rows: usize,
) -> Vec<DiffRegion> {
    let mut visited = vec![false; cells.len()];
    let mut components: Vec<CellStats> = Vec::new();
    let mut queue: VecDeque<(usize, usize)> = VecDeque::new();

    for gy in 0..grid_rows {
        for gx in 0..grid_cols {
            let idx = gy * grid_cols + gx;
            let Some(seed) = cells[idx] else {
                continue;
            };
            if visited[idx] {
                continue;
            }
            visited[idx] = true;
            let mut merged = seed;
            queue.push_back((gx, gy));

            while let Some((cx, cy)) = queue.pop_front() {
                let y_min = cy.saturating_sub(1);
                let y_max = (cy + 1).min(grid_rows.saturating_sub(1));
                let x_min = cx.saturating_sub(1);
                let x_max = (cx + 1).min(grid_cols.saturating_sub(1));

                for ny in y_min..=y_max {
                    for nx in x_min..=x_max {
                        let nidx = ny * grid_cols + nx;
                        if visited[nidx] {
                            continue;
                        }
                        if let Some(neighbor) = cells[nidx] {
                            visited[nidx] = true;
                            merged.changed += neighbor.changed;
                            merged.min_x = merged.min_x.min(neighbor.min_x);
                            merged.min_y = merged.min_y.min(neighbor.min_y);
                            merged.max_x = merged.max_x.max(neighbor.max_x);
                            merged.max_y = merged.max_y.max(neighbor.max_y);
                            queue.push_back((nx, ny));
                        }
                    }
                }
            }
            components.push(merged);
        }
    }

    // Sort largest diff clusters first; cap at MAX_DIFF_REGIONS by folding any excess into slot 31.
    components.sort_by(|a, b| {
        b.changed
            .cmp(&a.changed)
            .then_with(|| a.min_y.cmp(&b.min_y))
            .then_with(|| a.min_x.cmp(&b.min_x))
    });

    if components.len() > MAX_DIFF_REGIONS {
        let mut tail_union = components[MAX_DIFF_REGIONS - 1];
        for extra in components.drain(MAX_DIFF_REGIONS..) {
            tail_union.changed += extra.changed;
            tail_union.min_x = tail_union.min_x.min(extra.min_x);
            tail_union.min_y = tail_union.min_y.min(extra.min_y);
            tail_union.max_x = tail_union.max_x.max(extra.max_x);
            tail_union.max_y = tail_union.max_y.max(extra.max_y);
        }
        components[MAX_DIFF_REGIONS - 1] = tail_union;
    }

    components
        .into_iter()
        .map(|c| DiffRegion {
            x: c.min_x,
            y: c.min_y,
            width: c.max_x - c.min_x + 1,
            height: c.max_y - c.min_y + 1,
            changed_pixels: c.changed,
        })
        .collect()
}

fn draw_region_border(rgba: &mut [u8], img_w: u32, img_h: u32, region: &DiffRegion) {
    if img_w == 0 || img_h == 0 || region.width == 0 || region.height == 0 {
        return;
    }
    // Draw a 1px red frame immediately outside the region when space allows (clamped to image bounds).
    let x0 = region.x.saturating_sub(1);
    let y0 = region.y.saturating_sub(1);
    let x1 = region
        .x
        .saturating_add(region.width)
        .min(img_w.saturating_sub(1));
    let y1 = region
        .y
        .saturating_add(region.height)
        .min(img_h.saturating_sub(1));

    for x in x0..=x1 {
        set_pixel(rgba, img_w, img_h, x, y0, DIFF_REGION_BORDER_RGBA);
        set_pixel(rgba, img_w, img_h, x, y1, DIFF_REGION_BORDER_RGBA);
    }
    for y in y0..=y1 {
        set_pixel(rgba, img_w, img_h, x0, y, DIFF_REGION_BORDER_RGBA);
        set_pixel(rgba, img_w, img_h, x1, y, DIFF_REGION_BORDER_RGBA);
    }
}

fn set_pixel(rgba: &mut [u8], img_w: u32, img_h: u32, x: u32, y: u32, color: [u8; 4]) {
    if x >= img_w || y >= img_h {
        return;
    }
    let idx = ((y as usize) * (img_w as usize) + (x as usize)) * 4;
    rgba[idx..idx + 4].copy_from_slice(&color);
}

fn next_default_diff_path() -> Result<PathBuf, String> {
    let dir = crate::runtime::resolve_qa_data_subdir("visual-diff")?;
    let now_ms = crate::runtime::epoch_ms_now();
    let mut prev = LAST_DIFF_EPOCH_MS.load(Ordering::Relaxed);
    let unique_ms = loop {
        let next = now_ms.max(prev.saturating_add(1));
        match LAST_DIFF_EPOCH_MS.compare_exchange_weak(
            prev,
            next,
            Ordering::Relaxed,
            Ordering::Relaxed,
        ) {
            Ok(_) => break next,
            Err(actual) => prev = actual,
        }
    };
    Ok(dir.join(format!("diff-{unique_ms}.png")))
}

fn sha256_hex(bytes: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    format!("{:x}", hasher.finalize())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn make_rgb_png(width: u32, height: u32, fill: [u8; 3]) -> Vec<u8> {
        let mut rgb = Vec::with_capacity((width * height * 3) as usize);
        for _ in 0..(width * height) {
            rgb.extend_from_slice(&fill);
        }
        let mut out = Vec::new();
        {
            let mut encoder = Encoder::new(&mut out, width, height);
            encoder.set_color(ColorType::Rgb);
            encoder.set_depth(BitDepth::Eight);
            let mut writer = encoder.write_header().expect("png header");
            writer.write_image_data(&rgb).expect("png data");
        }
        out
    }

    fn make_rgba_png_with_rect(
        width: u32,
        height: u32,
        bg: [u8; 4],
        rect: (u32, u32, u32, u32),
        fg: [u8; 4],
    ) -> Vec<u8> {
        let mut rgba = vec![0_u8; (width * height * 4) as usize];
        for y in 0..height {
            for x in 0..width {
                let in_rect =
                    x >= rect.0 && x < rect.0 + rect.2 && y >= rect.1 && y < rect.1 + rect.3;
                let idx = ((y * width + x) * 4) as usize;
                rgba[idx..idx + 4].copy_from_slice(if in_rect { &fg } else { &bg });
            }
        }
        encode_rgba_png(width, height, &rgba).expect("encode rgba")
    }

    #[test]
    fn identical_pngs_report_zero_diff_and_pass() {
        let baseline = make_rgb_png(64, 48, [40, 90, 160]);
        let current = make_rgb_png(64, 48, [44, 92, 163]); // within default tolerance 8
        let opts = VisualDiffOptions {
            write_diff_png: false,
            ..VisualDiffOptions::default()
        };

        let report = compare_png_bytes(&baseline, &current, &opts, None).expect("compare ok");
        assert!(report.passed);
        assert!(report.dimensions_match);
        assert_eq!(report.baseline_width, 64);
        assert_eq!(report.baseline_height, 48);
        assert_eq!(report.total_pixels, 64 * 48);
        assert_eq!(report.changed_pixels, 0);
        assert_eq!(report.mismatch_pct, 0.0);
        assert!(report.regions.is_empty());
        assert!(report.diff_png_path.is_none());
        assert_eq!(report.baseline_sha256.len(), 64);
        assert_eq!(report.current_sha256.len(), 64);
    }

    #[test]
    fn mutated_rectangle_clusters_region_and_writes_valid_diff_png() {
        let baseline = make_rgba_png_with_rect(80, 60, [240, 240, 245, 255], (0, 0, 0, 0), [0; 4]);
        let current = make_rgba_png_with_rect(
            80,
            60,
            [240, 240, 245, 255],
            (20, 18, 12, 10),
            [20, 30, 220, 255],
        );

        let temp_dir = std::env::temp_dir().join(format!(
            "qa_forge_vdiff_test_{}_{}",
            std::process::id(),
            crate::runtime::epoch_ms_now()
        ));
        fs::create_dir_all(&temp_dir).expect("temp dir");
        let diff_file = temp_dir.join("diff-custom.png");

        let opts = VisualDiffOptions::default();
        let report =
            compare_png_bytes(&baseline, &current, &opts, Some(&diff_file)).expect("compare ok");

        assert!(report.dimensions_match);
        assert!(!report.passed);
        assert_eq!(report.changed_pixels, 12 * 10);
        assert!(report.mismatch_pct > opts.fail_threshold_pct);
        assert_eq!(report.regions.len(), 1);

        let reg = &report.regions[0];
        assert!(reg.x <= 20 && reg.x + reg.width >= 32);
        assert!(reg.y <= 18 && reg.y + reg.height >= 28);
        assert_eq!(reg.changed_pixels, 120);

        let saved_path = report.diff_png_path.as_deref().expect("diff path");
        let saved_bytes = fs::read(saved_path).expect("read diff png");
        let (dw, dh, decoded_rgba) = decode_png_to_rgba(&saved_bytes, "diff").expect("decode diff");
        assert_eq!((dw, dh), (80, 60));

        // Center of mutated rectangle must be bright magenta [255, 0, 128, 255].
        let center_idx = ((22 * 80 + 25) * 4) as usize;
        assert_eq!(
            &decoded_rgba[center_idx..center_idx + 4],
            &DIFF_CHANGED_RGBA
        );

        let _ = fs::remove_dir_all(&temp_dir);
    }

    #[test]
    fn dimension_mismatch_fails_cleanly_without_diff_png() {
        let small = make_rgb_png(32, 32, [10, 20, 30]);
        let wide = make_rgb_png(48, 32, [10, 20, 30]);
        let opts = VisualDiffOptions::default();

        let report = compare_png_bytes(&small, &wide, &opts, None).expect("compare ok");
        assert!(!report.passed);
        assert!(!report.dimensions_match);
        assert_eq!(report.baseline_width, 32);
        assert_eq!(report.current_width, 48);
        assert_eq!(report.mismatch_pct, 100.0);
        assert!(report.diff_png_path.is_none());
    }
}
