//! Raster strategy: decode each member image, and rasterize each member shape into the
//! same kind of image, then emit power-modulated scan lines.

use stencilcraft_dispatch::{DispatchError, StrategyEmit};
use stencilcraft_scan::raster::{
    DitherMethod as ScanDither, ImageView, RasterMode as ScanMode, RasterParams,
    raster as scan_raster,
};

use crate::laser::{Block, Sink};
use crate::sweep_out::{failed, write_scan_lines};

/// The Raster strategy: the member images in membership order, then the member shapes
/// rasterized into an image of their own, so a vector inside a Raster operation burns
/// like the picture it would rasterize to.
pub struct Raster;

impl<'a, 'w> StrategyEmit<Block<'a>, Sink<'w>> for Raster {
    fn emit(&self, block: &Block<'a>, sink: &mut Sink<'w>) -> Result<(), DispatchError> {
        let op = block.operation;
        if block.images.is_empty() && block.paths.is_empty() {
            sink.warnings
                .push(format!("operation {}: raster has no image", op.name));
            return Ok(());
        }
        let settings = block.operation.settings.raster.clone().unwrap_or_default();
        let params = settings.as_scan();
        let max_level = sink.power.max(1);
        let mut burned = 0usize;
        for image in &block.images {
            let (pixels, [x_mm, y_mm, width_mm, height_mm]) =
                stencilcraft_raster::burn_pixels(image)
                    .map_err(|e| failed(&op.name, e.to_string()))?;
            let view = ImageView {
                width_px: pixels.width(),
                height_px: pixels.height(),
                rgba: pixels.as_raw(),
                x_mm,
                y_mm,
                width_mm,
                height_mm,
            };
            let lines = scan_raster(&view, &params, max_level)
                .map_err(|e| failed(&op.name, e.to_string()))?;
            burned += lines.len();
            write_scan_lines(block, sink, &lines)?;
        }
        // Membership is geometry, but the strategy is an image one: the shape members are
        // rasterized into the bitmap this operation would have been given, and that bitmap
        // is burned. A vector therefore becomes pixels here, in the encoder, not in the
        // document.
        if !block.paths.is_empty() {
            match rasterize_paths(&block.paths, params.line_interval_mm) {
                Some(bitmap) => {
                    let view = ImageView {
                        width_px: bitmap.width_px,
                        height_px: bitmap.height_px,
                        rgba: &bitmap.rgba,
                        x_mm: bitmap.x_mm,
                        y_mm: bitmap.y_mm,
                        width_mm: bitmap.width_mm,
                        height_mm: bitmap.height_mm,
                    };
                    let lines = scan_raster(&view, &params, max_level)
                        .map_err(|e| failed(&op.name, e.to_string()))?;
                    burned += lines.len();
                    write_scan_lines(block, sink, &lines)?;
                }
                None => sink.warnings.push(format!(
                    "operation {}: the shape members enclose no region to raster",
                    op.name
                )),
            }
        }
        if burned == 0 {
            // Every pixel is transparent or below the threshold: say so instead of showing
            // an operation with no strokes and no reason.
            sink.warnings.push(format!(
                "operation {}: raster produced no scan line (every pixel is transparent or below the threshold)",
                op.name
            ));
        }
        Ok(())
    }
}

/// A rasterized region: the RGBA bitmap and the millimetres it covers, ready to be handed
/// to the same scan every placed image goes through.
struct Rasterized {
    rgba: Vec<u8>,
    width_px: u32,
    height_px: u32,
    x_mm: f64,
    y_mm: f64,
    width_mm: f64,
    height_mm: f64,
}

/// Vertical samples per cell when measuring how much of it the region covers. The
/// horizontal extent of a span is measured exactly, so four rows keep the edges smooth.
const SAMPLES_PER_CELL: usize = 4;

/// Rasterize the operation's shape members into one bitmap: their filled regions in black
/// on white, on a grid as fine as the scan interval. Closed subpaths fill with the even-odd
/// rule, the way the canvas paints them; open ones enclose nothing and burn nothing.
fn rasterize_paths(paths: &[kurbo::BezPath], cell_mm: f64) -> Option<Rasterized> {
    // Only closed subpaths enclose a region. An open polyline's edges have no inside, and
    // pairing its crossings would burn the band between them.
    let polylines: Vec<stencilcraft_geom::Polyline> = paths
        .iter()
        .flat_map(|path| {
            stencilcraft_geom::path_to_polylines(path, stencilcraft_geom::DEFAULT_FLATTEN_STEPS)
        })
        .filter(|polyline| polyline.closed)
        .collect();

    let (mut left, mut right) = (f64::INFINITY, f64::NEG_INFINITY);
    let (mut bottom, mut top) = (f64::INFINITY, f64::NEG_INFINITY);
    for polyline in &polylines {
        for point in &polyline.points {
            left = left.min(point.x);
            right = right.max(point.x);
            bottom = bottom.min(point.y);
            top = top.max(point.y);
        }
    }
    if !(left.is_finite() && right.is_finite() && bottom.is_finite() && top.is_finite()) {
        return None;
    }
    let width_mm = right - left;
    let height_mm = top - bottom;
    if !(width_mm > 0.0 && height_mm > 0.0) {
        return None;
    }

    let mut edges: Vec<(f64, f64, f64, f64)> = Vec::new();
    for polyline in &polylines {
        let points = &polyline.points;
        if points.len() < 2 {
            continue;
        }
        for pair in points.windows(2) {
            edges.push((pair[0].x, pair[0].y, pair[1].x, pair[1].y));
        }
        if polyline.closed
            && let (Some(first), Some(last)) = (points.first(), points.last())
            && first != last
        {
            edges.push((last.x, last.y, first.x, first.y));
        }
    }
    if edges.is_empty() {
        return None;
    }

    let cell = if cell_mm.is_finite() && cell_mm > 0.0 {
        cell_mm
    } else {
        0.1
    };
    let mut cols = (width_mm / cell).ceil().max(1.0);
    let mut rows = (height_mm / cell).ceil().max(1.0);
    // The scan crate caps the source it accepts; keep the bitmap inside the same budget by
    // sampling coarser instead of failing an export the operation could still burn.
    let cap = stencilcraft_scan::MAX_RASTER_SOURCE_PIXELS as f64;
    let line_cap = stencilcraft_scan::MAX_RASTER_LINES as f64;
    while cols * rows > cap || cols > line_cap || rows > line_cap {
        cols = (cols * 0.9).max(1.0);
        rows = (rows * 0.9).max(1.0);
    }
    let cols = cols.floor() as usize;
    let rows = rows.floor() as usize;
    if cols == 0 || rows == 0 {
        return None;
    }

    let cell_w = width_mm / cols as f64;
    let cell_h = height_mm / rows as f64;
    let mut rgba = vec![0u8; cols.saturating_mul(rows).saturating_mul(4)];
    let mut coverage = vec![0f32; cols];
    let mut crossings: Vec<f64> = Vec::new();
    for row in 0..rows {
        coverage.iter_mut().for_each(|value| *value = 0.0);
        for sample in 0..SAMPLES_PER_CELL {
            let offset = (sample as f64 + 0.5) / SAMPLES_PER_CELL as f64;
            let y = top - (row as f64 + offset) * cell_h;
            crossings.clear();
            for (x0, y0, x1, y1) in &edges {
                if (*y0 <= y) != (*y1 <= y) {
                    let t = (y - y0) / (y1 - y0);
                    crossings.push(x0 + t * (x1 - x0));
                }
            }
            if crossings.len() < 2 {
                continue;
            }
            crossings.sort_by(f64::total_cmp);
            for span in crossings.as_chunks::<2>().0 {
                let mut f0 = (span[0] - left) / cell_w;
                let mut f1 = (span[1] - left) / cell_w;
                if f1 < f0 {
                    std::mem::swap(&mut f0, &mut f1);
                }
                let f0 = f0.clamp(0.0, cols as f64);
                let f1 = f1.clamp(0.0, cols as f64);
                if f1 <= f0 {
                    continue;
                }
                let start = f0.floor() as usize;
                let end = (f1.ceil() as usize).min(cols);
                for (col, covered) in coverage.iter_mut().enumerate().take(end).skip(start) {
                    let lo = f0.max(col as f64);
                    let hi = f1.min((col + 1) as f64);
                    if hi > lo {
                        *covered += (hi - lo) as f32;
                    }
                }
            }
        }
        let base = row.saturating_mul(cols).saturating_mul(4);
        for (col, covered) in coverage.iter().enumerate() {
            // Ink is black on white: a fully covered cell is 0 (burns), a free one 255.
            let covered = (covered / SAMPLES_PER_CELL as f32).clamp(0.0, 1.0);
            let value = ((1.0 - covered) * 255.0).round() as u8;
            let index = base.saturating_add(col.saturating_mul(4));
            if let Some(pixel) = rgba.get_mut(index..index.saturating_add(4)) {
                pixel[0] = value;
                pixel[1] = value;
                pixel[2] = value;
                pixel[3] = 255;
            }
        }
    }

    Some(Rasterized {
        rgba,
        width_px: cols as u32,
        height_px: rows as u32,
        x_mm: left,
        y_mm: bottom,
        width_mm,
        height_mm,
    })
}

trait AsScan {
    fn as_scan(&self) -> RasterParams;
}

impl AsScan for stencilcraft_doc::RasterSettings {
    fn as_scan(&self) -> RasterParams {
        RasterParams {
            line_interval_mm: self.line_interval_mm,
            mode: match self.mode {
                stencilcraft_doc::RasterMode::Threshold => ScanMode::Threshold,
                stencilcraft_doc::RasterMode::Dither => ScanMode::Dither,
                stencilcraft_doc::RasterMode::Grayscale => ScanMode::Grayscale,
            },
            threshold: self.threshold,
            min_power_pct: self.min_power_pct,
            max_power_pct: self.max_power_pct,
            invert: self.invert,
            scan_angle_deg: self.scan_angle_deg,
            bidirectional: self.bidirectional,
            overscan_mm: self.overscan_mm,
            dither: match self.dither {
                stencilcraft_doc::DitherMethod::Bayer => ScanDither::Bayer,
                stencilcraft_doc::DitherMethod::ErrorDiffusion => ScanDither::ErrorDiffusion,
            },
        }
    }
}
