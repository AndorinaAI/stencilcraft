//! Raster scan emission: an RGBA image placed in millimetres becomes ordered
//! laser-on runs with optional grayscale, dithering and overscan.

use kurbo::Point;
use serde::{Deserialize, Serialize};

use crate::{
    MAX_RASTER_CELLS, MAX_RASTER_LINES, MAX_RASTER_RUNS, MAX_RASTER_SOURCE_PIXELS, Move, ScanError,
    ScanLine, check_level, check_range,
};

/// How an image's luminance becomes laser power.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum RasterMode {
    Threshold,
    Dither,
    Grayscale,
}

/// The on/off pattern used by [`RasterMode::Dither`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum DitherMethod {
    Bayer,
    ErrorDiffusion,
}

/// Parameters of a raster fill, in millimetres and degrees.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct RasterParams {
    pub line_interval_mm: f64,
    pub mode: RasterMode,
    pub threshold: u8,
    pub min_power_pct: f64,
    pub max_power_pct: f64,
    pub invert: bool,
    pub scan_angle_deg: f64,
    pub bidirectional: bool,
    pub overscan_mm: f64,
    pub dither: DitherMethod,
}

impl Default for RasterParams {
    fn default() -> Self {
        Self {
            line_interval_mm: 0.1,
            mode: RasterMode::Grayscale,
            threshold: 128,
            min_power_pct: 0.0,
            max_power_pct: 100.0,
            invert: false,
            scan_angle_deg: 0.0,
            bidirectional: true,
            overscan_mm: 2.0,
            dither: DitherMethod::Bayer,
        }
    }
}

impl RasterParams {
    /// Check every parameter against the spec B ranges.
    pub fn validate(&self) -> Result<(), ScanError> {
        check_range(self.line_interval_mm, 0.02, 5.0, "line_interval_mm")?;
        check_range(self.min_power_pct, 0.0, 100.0, "min_power_pct")?;
        check_range(self.max_power_pct, 0.0, 100.0, "max_power_pct")?;
        if self.min_power_pct > self.max_power_pct {
            return Err(ScanError::Param(
                "min_power_pct must not exceed max_power_pct".to_string(),
            ));
        }
        if !matches!(self.scan_angle_deg, 0.0 | 90.0) {
            return Err(ScanError::Param(format!(
                "scan_angle_deg must be 0 or 90 (got {})",
                self.scan_angle_deg
            )));
        }
        check_range(self.overscan_mm, 0.0, 50.0, "overscan_mm")?;
        Ok(())
    }
}

/// A placed RGBA image, in pixels and millimetres.
#[derive(Debug, Clone, Copy)]
pub struct ImageView<'a> {
    pub width_px: u32,
    pub height_px: u32,
    pub rgba: &'a [u8],
    pub x_mm: f64,
    pub y_mm: f64,
    pub width_mm: f64,
    pub height_mm: f64,
}

struct Run {
    start: usize,
    end: usize,
    level: u32,
}

/// Raster `image` into ordered scan lines. The image's grid is capped before any
/// pixel-sized allocation.
pub fn raster(
    image: &ImageView<'_>,
    params: &RasterParams,
    max_level: u32,
) -> Result<Vec<ScanLine>, ScanError> {
    params.validate()?;
    check_level(max_level)?;
    validate_image(image)?;

    let cols = axis_cells(image.width_mm, params.line_interval_mm, "columns")?;
    let rows = axis_cells(image.height_mm, params.line_interval_mm, "rows")?;
    let cells = (cols as u64)
        .checked_mul(rows as u64)
        .ok_or_else(|| ScanError::TooLarge("raster grid overflows".to_string()))?;
    if cells > MAX_RASTER_CELLS {
        return Err(ScanError::TooLarge(format!(
            "raster needs {cells} cells, more than {MAX_RASTER_CELLS}"
        )));
    }

    let width = usize::try_from(image.width_px)
        .map_err(|_| ScanError::BadImage("image width does not fit memory".to_string()))?;
    let height = usize::try_from(image.height_px)
        .map_err(|_| ScanError::BadImage("image height does not fit memory".to_string()))?;
    let source = luminance_source(image, width, height);
    let grid = SourceGrid {
        pixels: &source,
        width,
        height,
        cols,
        rows,
    };
    let mut luminance = Vec::with_capacity(cells as usize);
    for row in 0..rows {
        for col in 0..cols {
            luminance.push(box_luminance(&grid, col, row));
        }
    }

    let adjusted: Vec<u8> = luminance
        .iter()
        .map(|&value| if params.invert { 255 - value } else { value })
        .collect();
    let levels = levels(&adjusted, cols, rows, params, max_level);
    emit(&levels, cols, rows, image, params)
}

fn validate_image(image: &ImageView<'_>) -> Result<(), ScanError> {
    if image.width_px == 0 || image.height_px == 0 {
        return Err(ScanError::BadImage(
            "image width and height must be non-zero".to_string(),
        ));
    }
    let pixels = u64::from(image.width_px)
        .checked_mul(u64::from(image.height_px))
        .ok_or_else(|| ScanError::TooLarge("image pixel count overflows".to_string()))?;
    if pixels > MAX_RASTER_SOURCE_PIXELS {
        return Err(ScanError::TooLarge(format!(
            "image has {pixels} pixels, more than {MAX_RASTER_SOURCE_PIXELS}"
        )));
    }
    let expected = pixels.checked_mul(4);
    if expected != Some(image.rgba.len() as u64) {
        return Err(ScanError::BadImage(
            "RGBA length does not match the image dimensions".to_string(),
        ));
    }
    if !(image.x_mm.is_finite() && image.y_mm.is_finite()) {
        return Err(ScanError::BadImage(
            "image position must be finite".to_string(),
        ));
    }
    if !(image.width_mm.is_finite()
        && image.height_mm.is_finite()
        && image.width_mm > 0.0
        && image.height_mm > 0.0)
    {
        return Err(ScanError::BadImage(
            "image size must be finite and positive".to_string(),
        ));
    }
    // A placement whose pixel is below the millimetre resolution collapses powered
    // runs onto one point; reject it instead of emitting zero-length strokes.
    let pixel = |mm: f64, px: u32| mm / f64::from(px);
    if pixel(image.width_mm, image.width_px) < 1e-9
        || pixel(image.height_mm, image.height_px) < 1e-9
    {
        return Err(ScanError::BadImage(
            "image placement collapses a pixel to zero length".to_string(),
        ));
    }
    Ok(())
}

fn axis_cells(mm: f64, interval: f64, what: &str) -> Result<usize, ScanError> {
    let raw = mm / interval;
    if !raw.is_finite() {
        return Err(ScanError::TooLarge(format!("raster {what} are not finite")));
    }
    let cells = raw.round().max(1.0);
    if cells > MAX_RASTER_LINES as f64 {
        return Err(ScanError::TooLarge(format!(
            "raster needs {cells} {what}, more than {MAX_RASTER_LINES}"
        )));
    }
    Ok(cells as usize)
}

fn luminance_source(image: &ImageView<'_>, width: usize, height: usize) -> Vec<u8> {
    let mut source = Vec::with_capacity(width.saturating_mul(height));
    for y in 0..height {
        for x in 0..width {
            let index = (y.saturating_mul(width).saturating_add(x)).saturating_mul(4);
            let channel = |offset: usize| {
                image
                    .rgba
                    .get(index.saturating_add(offset))
                    .copied()
                    .unwrap_or(255)
            };
            source.push(pixel_luminance([
                channel(0),
                channel(1),
                channel(2),
                channel(3),
            ]));
        }
    }
    source
}

fn pixel_luminance([red, green, blue, alpha]: [u8; 4]) -> u8 {
    let alpha = u32::from(alpha);
    let composite =
        |value: u8| -> u32 { (u32::from(value) * alpha + 255 * (255 - alpha) + 127) / 255 };
    let red = composite(red);
    let green = composite(green);
    let blue = composite(blue);
    ((299 * red + 587 * green + 114 * blue) / 1000).min(255) as u8
}

struct SourceGrid<'a> {
    pixels: &'a [u8],
    width: usize,
    height: usize,
    cols: usize,
    rows: usize,
}

fn box_luminance(grid: &SourceGrid<'_>, col: usize, row: usize) -> u8 {
    let width = grid.width;
    let height = grid.height;
    let cols = grid.cols;
    let rows = grid.rows;
    let left = col as f64 * width as f64 / cols as f64;
    let right = (col + 1) as f64 * width as f64 / cols as f64;
    let bottom = row as f64 * height as f64 / rows as f64;
    let top = (row + 1) as f64 * height as f64 / rows as f64;
    let source_bottom = height as f64 - bottom;
    let source_top = height as f64 - top;

    let x0 = left.floor() as usize;
    let x1 = right.ceil().min(width as f64) as usize;
    let y0 = source_top.floor().min(height as f64) as usize;
    let y1 = source_bottom.ceil().min(height as f64) as usize;

    let mut sum = 0.0;
    let mut weight = 0.0;
    for y in y0..y1 {
        let overlap_y = (source_bottom.min(y as f64 + 1.0) - source_top.max(y as f64)).max(0.0);
        if overlap_y <= 0.0 {
            continue;
        }
        for x in x0..x1 {
            let overlap_x = (right.min(x as f64 + 1.0) - left.max(x as f64)).max(0.0);
            if overlap_x <= 0.0 {
                continue;
            }
            let area = overlap_x * overlap_y;
            let value = grid
                .pixels
                .get(y.saturating_mul(width).saturating_add(x))
                .copied()
                .unwrap_or(255);
            sum += f64::from(value) * area;
            weight += area;
        }
    }
    if weight <= 0.0 {
        return 0;
    }
    (sum / weight + 0.5).clamp(0.0, 255.0) as u8
}

fn levels(
    luminance: &[u8],
    cols: usize,
    rows: usize,
    params: &RasterParams,
    max_level: u32,
) -> Vec<u32> {
    match params.mode {
        RasterMode::Threshold => luminance
            .iter()
            .map(|&value| {
                if value < params.threshold {
                    max_level
                } else {
                    0
                }
            })
            .collect(),
        RasterMode::Dither => match params.dither {
            DitherMethod::Bayer => bayer_levels(luminance, cols, rows, max_level),
            DitherMethod::ErrorDiffusion => {
                error_diffusion_levels(luminance, cols, rows, params.scan_angle_deg, max_level)
            }
        },
        RasterMode::Grayscale => luminance
            .iter()
            .map(|&value| grayscale_level(value, params, max_level))
            .collect(),
    }
}

fn grayscale_level(value: u8, params: &RasterParams, max_level: u32) -> u32 {
    let darkness = 1.0 - f64::from(value) / 255.0;
    let power = params.min_power_pct + (params.max_power_pct - params.min_power_pct) * darkness;
    let level = (f64::from(max_level) * power / 100.0)
        .round()
        .clamp(0.0, f64::from(max_level));
    level as u32
}

fn bayer_levels(luminance: &[u8], cols: usize, rows: usize, max_level: u32) -> Vec<u32> {
    let mut levels = vec![0; luminance.len()];
    for row in 0..rows {
        for col in 0..cols {
            let index = row.saturating_mul(cols).saturating_add(col);
            let value = luminance.get(index).copied().unwrap_or(255);
            let threshold = (u16::from(bayer_value(col, row)) * 4 + 2) as u8;
            if let Some(slot) = levels.get_mut(index) {
                *slot = if value < threshold { max_level } else { 0 };
            }
        }
    }
    levels
}

fn bayer_value(x: usize, y: usize) -> u8 {
    fn recurse(x: usize, y: usize, size: usize) -> u8 {
        if size <= 1 {
            return 0;
        }
        let half = size / 2;
        let base = recurse(x % half, y % half, half) * 4;
        let add = match (y / half, x / half) {
            (0, 0) => 0,
            (0, _) => 2,
            (_, 0) => 3,
            _ => 1,
        };
        base + add
    }
    // The 8×8 threshold matrix repeats; reduce both axes modulo the tile size so
    // cell (8, 0) sees the same threshold as (0, 0).
    recurse(x % 8, y % 8, 8)
}

fn error_diffusion_levels(
    luminance: &[u8],
    cols: usize,
    rows: usize,
    angle_deg: f64,
    max_level: u32,
) -> Vec<u32> {
    let mut work: Vec<i32> = luminance.iter().map(|&value| i32::from(value)).collect();
    let mut levels = vec![0; luminance.len()];
    let column_scan = angle_deg == 90.0;

    let (right, down_left, down, down_right) = if column_scan {
        ((0, 1), (1, -1), (1, 0), (1, 1))
    } else {
        ((1, 0), (-1, 1), (0, 1), (1, 1))
    };

    let mut diffuse = |col: usize, row: usize| {
        let index = row.saturating_mul(cols).saturating_add(col);
        let old = work.get(index).copied().unwrap_or(255).clamp(0, 255);
        let on = old < 128;
        let next = if on { 0 } else { 255 };
        if let Some(slot) = levels.get_mut(index) {
            *slot = if on { max_level } else { 0 };
        }
        let error = old - next;
        add_error(&mut work, cols, rows, col, row, right, error * 7 / 16);
        add_error(&mut work, cols, rows, col, row, down_left, error * 3 / 16);
        add_error(&mut work, cols, rows, col, row, down, error * 5 / 16);
        add_error(&mut work, cols, rows, col, row, down_right, error / 16);
    };

    if column_scan {
        for col in 0..cols {
            for row in 0..rows {
                diffuse(col, row);
            }
        }
    } else {
        for row in 0..rows {
            for col in 0..cols {
                diffuse(col, row);
            }
        }
    }
    levels
}

fn add_error(
    work: &mut [i32],
    cols: usize,
    rows: usize,
    col: usize,
    row: usize,
    (dc, dr): (isize, isize),
    error: i32,
) {
    let Some(next_col) = col.checked_add_signed(dc) else {
        return;
    };
    let Some(next_row) = row.checked_add_signed(dr) else {
        return;
    };
    if next_col >= cols || next_row >= rows {
        return;
    }
    let Some(index) = next_row
        .checked_mul(cols)
        .and_then(|base| base.checked_add(next_col))
    else {
        return;
    };
    if let Some(slot) = work.get_mut(index) {
        *slot = slot.saturating_add(error);
    }
}

fn emit(
    levels: &[u32],
    cols: usize,
    rows: usize,
    image: &ImageView<'_>,
    params: &RasterParams,
) -> Result<Vec<ScanLine>, ScanError> {
    let column_scan = params.scan_angle_deg == 90.0;
    let line_count = if column_scan { cols } else { rows };
    let pitch_x = image.width_mm / cols as f64;
    let pitch_y = image.height_mm / rows as f64;
    let mut out = Vec::new();
    let mut runs_emitted = 0usize;

    for line in 0..line_count {
        let mut cells = Vec::new();
        let line_len = if column_scan { rows } else { cols };
        for position in 0..line_len {
            let index = if column_scan {
                position.saturating_mul(cols).saturating_add(line)
            } else {
                line.saturating_mul(cols).saturating_add(position)
            };
            cells.push(levels.get(index).copied().unwrap_or(0));
        }

        let mut runs = Vec::new();
        let mut position = 0usize;
        while position < cells.len() {
            let level = cells.get(position).copied().unwrap_or(0);
            let start = position;
            while position + 1 < cells.len()
                && cells.get(position + 1).copied().unwrap_or(0) == level
            {
                position += 1;
            }
            let end = position + 1;
            if level > 0 {
                runs.push(Run { start, end, level });
            }
            position += 1;
        }
        if runs.is_empty() {
            continue;
        }

        let reverse = params.bidirectional && line % 2 == 1;
        let ordered: Vec<Run> = if reverse {
            runs.into_iter()
                .rev()
                .map(|run| Run {
                    start: run.end,
                    end: run.start,
                    level: run.level,
                })
                .collect()
        } else {
            runs
        };

        runs_emitted = runs_emitted.saturating_add(ordered.len());
        if runs_emitted > MAX_RASTER_RUNS {
            return Err(ScanError::TooLarge(format!(
                "raster needs more than {MAX_RASTER_RUNS} runs"
            )));
        }

        let fixed = if column_scan {
            image.x_mm + (line as f64 + 0.5) * pitch_x
        } else {
            image.y_mm + (line as f64 + 0.5) * pitch_y
        };
        let point = |position: f64| {
            if column_scan {
                Point::new(fixed, position)
            } else {
                Point::new(position, fixed)
            }
        };
        let base = if column_scan { image.y_mm } else { image.x_mm };
        let pitch = if column_scan { pitch_y } else { pitch_x };
        let at = |cell: usize| base + cell as f64 * pitch;
        let direction = if reverse { -1.0 } else { 1.0 };

        let Some(first) = ordered.first() else {
            continue;
        };
        let mut moves = Vec::with_capacity(ordered.len() * 2 + 2);
        let first_start = at(first.start);
        if params.overscan_mm > 0.0 {
            moves.push(Move::Rapid(point(
                first_start - direction * params.overscan_mm,
            )));
            moves.push(Move::Feed {
                to: point(first_start),
                level: 0,
            });
        } else {
            moves.push(Move::Rapid(point(first_start)));
        }

        for (index, run) in ordered.iter().enumerate() {
            moves.push(Move::Feed {
                to: point(at(run.end)),
                level: run.level,
            });
            if let Some(next) = ordered.get(index + 1) {
                moves.push(Move::Rapid(point(at(next.start))));
            }
        }
        if params.overscan_mm > 0.0
            && let Some(last) = ordered.last()
        {
            moves.push(Move::Feed {
                to: point(at(last.end) + direction * params.overscan_mm),
                level: 0,
            });
        }
        out.push(ScanLine { moves });
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::bayer_value;

    #[test]
    fn bayer_tile_has_every_threshold_once() {
        let mut seen = [0u8; 64];
        for y in 0..8 {
            for x in 0..8 {
                let value = bayer_value(x, y);
                assert!(value < 64, "value {value} at ({x}, {y})");
                seen[value as usize] += 1;
            }
        }
        assert!(
            seen.iter().all(|count| *count == 1),
            "thresholds 0..63 each once"
        );
    }

    #[test]
    fn bayer_repeats_every_eight_cells() {
        for y in 0..8 {
            for x in 0..8 {
                assert_eq!(
                    bayer_value(x, y),
                    bayer_value(x + 8, y + 8),
                    "cell ({x}, {y}) must repeat one tile later"
                );
            }
        }
    }
}
