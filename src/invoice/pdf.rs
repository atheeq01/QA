//! Independent parsing and pixel inspection of the PDF delivered by Chrome.

use super::{MAX_PDF, read_limited, verify};
use pdf_oxide::geometry::Rect;
use pdf_oxide::layout::TextChar;
use pdf_oxide::rendering::{self, ImageFormat, RenderOptions, RenderedImage};
use pdf_oxide::{PdfDocument, xref};
use std::io::Cursor;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};

const MAX_PAGE_CHARS: usize = 4096;
const MAX_TOTAL_CHARS: usize = 16384;
const INSPECT_DPI: u32 = 144;
const THUMBNAIL_DPI: u32 = 50;
const CROP_TOLERANCE: f32 = 0.5;

pub(super) fn inspect(dir: &Path, cancel: &AtomicBool) -> Result<verify::Pdf, String> {
    let bytes = read_limited(&dir.join("delivered.pdf"), MAX_PDF)?;
    let end = bytes
        .iter()
        .rposition(|b| !b.is_ascii_whitespace() && *b != 0);
    if !bytes.starts_with(b"%PDF-") || !end.is_some_and(|end| bytes[..=end].ends_with(b"%%EOF")) {
        return Err("Delivered PDF is missing its PDF header or final EOF marker.".into());
    }
    let mut reader = Cursor::new(&bytes);
    let offset = xref::find_xref_offset(&mut reader).map_err(|error| error.to_string())?;
    xref::parse_xref(&mut reader, offset)
        .map_err(|error| format!("Damaged PDF cross-reference: {error}"))?;
    let doc = PdfDocument::from_bytes(bytes).map_err(|error| error.to_string())?;
    let count = doc.page_count().map_err(|error| error.to_string())?;
    if doc.is_encrypted() || !(1..=8).contains(&count) {
        return Err("Invoice PDF must be unencrypted and contain 1 to 8 pages.".into());
    }

    let mut pages = Vec::with_capacity(count);
    let mut total_chars = 0;
    for index in 0..count {
        if cancel.load(Ordering::Relaxed) {
            return Err("PDF inspection cancelled.".into());
        }
        let (left, bottom, right, top) =
            doc.get_page_visible_box(index).map_err(|e| e.to_string())?;
        let box_width = right - left;
        let box_height = top - bottom;
        if ![box_width, box_height]
            .into_iter()
            .all(|n| (1.0..=1200.0).contains(&n))
        {
            return Err("Invoice PDF page dimensions are outside the supported bounds.".into());
        }
        let rotation = doc
            .get_page_rotation(index)
            .map_err(|error| error.to_string())?
            .rem_euclid(360);
        let (width, height) = if rotation == 90 || rotation == 270 {
            (box_height, box_width)
        } else {
            (box_width, box_height)
        };
        let mut glyphs = doc
            .extract_chars(index)
            .map_err(|error| error.to_string())?;
        total_chars += glyphs.len();
        if glyphs.len() > MAX_PAGE_CHARS || total_chars > MAX_TOTAL_CHARS {
            return Err("Invoice PDF character count exceeds supported bounds.".into());
        }
        glyphs.sort_by(|a, b| {
            b.origin_y
                .total_cmp(&a.origin_y)
                .then_with(|| a.origin_x.total_cmp(&b.origin_x))
        });
        let mut image_options = RenderOptions::default();
        image_options.dpi = INSPECT_DPI;
        image_options.format = ImageFormat::RawRgba8;
        let pixels = rendering::render_page(&doc, index, &image_options)
            .map_err(|error| error.to_string())?;
        let mut thumbnail_options = RenderOptions::default();
        thumbnail_options.dpi = THUMBNAIL_DPI;
        let thumbnail = rendering::render_page(&doc, index, &thumbnail_options)
            .map_err(|error| error.to_string())?;
        crate::cli::write_atomic_bytes(
            &dir.join(format!("page-{}.png", index + 1)),
            thumbnail.as_bytes(),
        )?;

        let raster = PageRaster {
            pixels,
            left,
            bottom,
            right,
            top,
            rotation,
        };
        let mut lines = Vec::new();
        let mut remaining = glyphs.as_mut_slice();
        while let Some(first) = remaining.first() {
            let length = remaining
                .partition_point(|glyph| first.origin_y - glyph.origin_y <= 1.0)
                .max(1);
            let (line, rest) = remaining.split_at_mut(length);
            if let Some(line) = inspect_line(line, &raster) {
                lines.push(line);
            }
            remaining = rest;
        }
        pages.push(verify::Page {
            number: index + 1,
            width: f64::from(width),
            height: f64::from(height),
            lines,
        });
    }
    let pdf = verify::Pdf { pages };
    let report = serde_json::to_vec(&pdf).map_err(|error| error.to_string())?;
    crate::cli::write_atomic_bytes(&dir.join("parsed.json"), &report)?;
    Ok(pdf)
}

fn inspect_line(glyphs: &mut [TextChar], raster: &PageRaster) -> Option<verify::Line> {
    glyphs.sort_by(|a, b| a.origin_x.total_cmp(&b.origin_x));
    let mut text = String::new();
    let mut previous: Option<&TextChar> = None;
    for glyph in glyphs.iter() {
        if previous.is_some_and(|p| {
            !p.char.is_whitespace()
                && !glyph.char.is_whitespace()
                && glyph.origin_x - (p.bbox.x + p.bbox.width) > 0.25 * p.font_size
        }) {
            text.push(' ');
        }
        text.push(glyph.char);
        previous = Some(glyph);
    }
    let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let first = text.split(' ').next()?;
    let row = first.len() == 4
        && first.starts_with('L')
        && first[1..].bytes().all(|b| b.is_ascii_digit());
    if !row
        && !["INVOICE ", "TRANSACTION ", "BUILD ", "CURRENCY ", "TOTAL "]
            .iter()
            .any(|prefix| text.starts_with(prefix))
    {
        return None;
    }
    let mut seen = Vec::new();
    let visible = glyphs
        .iter()
        .filter(|glyph| !glyph.char.is_whitespace())
        .all(|glyph| {
            if glyph.char == '\u{fffd}'
                || glyph.char.is_control()
                || !raster.has_ink(glyph.bbox)
                || seen
                    .iter()
                    .any(|prior| excessive_overlap(*prior, glyph.bbox))
            {
                return false;
            }
            seen.push(glyph.bbox);
            true
        });
    Some(verify::Line { text, visible })
}

fn excessive_overlap(a: Rect, b: Rect) -> bool {
    let width = (a.x + a.width).min(b.x + b.width) - a.x.max(b.x);
    let height = (a.y + a.height).min(b.y + b.height) - a.y.max(b.y);
    width.max(0.0) * height.max(0.0) > 0.5 * (a.width * a.height).min(b.width * b.height)
}

struct PageRaster {
    pixels: RenderedImage,
    left: f32,
    bottom: f32,
    right: f32,
    top: f32,
    rotation: i32,
}

impl PageRaster {
    fn has_ink(&self, bbox: Rect) -> bool {
        let (x0, y0, x1, y1) = (bbox.x, bbox.y, bbox.x + bbox.width, bbox.y + bbox.height);
        if ![x0, y0, x1, y1].into_iter().all(f32::is_finite)
            || bbox.width < 0.5
            || bbox.height < 0.5
            || x0 < self.left - CROP_TOLERANCE
            || x1 > self.right + CROP_TOLERANCE
            || y0 < self.bottom - CROP_TOLERANCE
            || y1 > self.top + CROP_TOLERANCE
        {
            return false;
        }
        let (x, y, width, height) = match self.rotation {
            90 => (y0 - self.bottom, x0 - self.left, bbox.height, bbox.width),
            180 => (self.right - x1, y0 - self.bottom, bbox.width, bbox.height),
            270 => (self.top - y1, self.right - x1, bbox.height, bbox.width),
            _ => (x0 - self.left, self.top - y1, bbox.width, bbox.height),
        };
        let scale = INSPECT_DPI as f32 / 72.0;
        let w = self.pixels.width as usize;
        let h = self.pixels.height as usize;
        let x0 = ((x * scale).floor() as usize).min(w);
        let x1 = (((x + width) * scale).ceil() as usize).min(w);
        let y0 = ((y * scale).floor() as usize).min(h);
        let y1 = (((y + height) * scale).ceil() as usize).min(h);
        let area = (x1 - x0) * (y1 - y0);
        let mut ink = 0;
        for row in y0..y1 {
            let start = 4 * (row * w + x0);
            let end = 4 * (row * w + x1);
            let Some(pixels) = self.pixels.data.get(start..end) else {
                return false;
            };
            ink += pixels
                .as_chunks::<4>()
                .0
                .iter()
                .filter(|rgba| {
                    299 * u32::from(rgba[0]) + 587 * u32::from(rgba[1]) + 114 * u32::from(rgba[2])
                        <= 235_000
                })
                .count();
        }
        ink >= 3 && ink * 50 >= area
    }
}
