//! Raster strategy: decode each member image and emit power-modulated scan lines.

use stencilcraft_dispatch::{DispatchError, StrategyEmit};
use stencilcraft_scan::raster::{
    DitherMethod as ScanDither, ImageView, RasterMode as ScanMode, RasterParams,
    raster as scan_raster,
};

use crate::laser::{Block, Sink};
use crate::sweep_out::{failed, write_scan_lines};

/// The Raster strategy: one image at a time, in membership order.
pub struct Raster;

impl<'a, 'w> StrategyEmit<Block<'a>, Sink<'w>> for Raster {
    fn emit(&self, block: &Block<'a>, sink: &mut Sink<'w>) -> Result<(), DispatchError> {
        let op = block.operation;
        if block.images.is_empty() {
            sink.warnings
                .push(format!("operation {}: raster has no image", op.name));
            return Ok(());
        }
        let params = op.settings.raster.clone().unwrap_or_default().as_scan();
        let max_level = sink.power.max(1);
        let mut burned = 0usize;
        for image in &block.images {
            let pixels = stencilcraft_raster::image_pixels(image)
                .map_err(|e| failed(&op.name, e.to_string()))?;
            let view = ImageView {
                width_px: image.width_px,
                height_px: image.height_px,
                rgba: pixels.as_raw(),
                x_mm: image.x_mm,
                y_mm: image.y_mm,
                width_mm: image.width_mm,
                height_mm: image.height_mm,
            };
            let lines = scan_raster(&view, &params, max_level)
                .map_err(|e| failed(&op.name, e.to_string()))?;
            burned += lines.len();
            write_scan_lines(block, sink, &lines)?;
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
