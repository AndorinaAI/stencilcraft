//! The Laser tool, registered on the two-axis dispatch, and its strategies.
//!
//! A [`Block`] is one operation and its flattened polylines. The [`Laser`] driver's `prepare`
//! applies the operation's effective power, feed and passes to the shared writer; its strategies
//! (Line, Fill, KissCut, DieCut) write the contours. The dispatch in
//! [`crate::default_registry`] decides which tools reach this driver: under ADR 0003 policy 2A
//! only the Laser process is registered, so driverless tools are skipped, never burned as laser.

use stencilcraft_dispatch::{DispatchError, StrategyEmit, ToolDriver};
use stencilcraft_doc::{Operation, Process, Strategy};
use stencilcraft_geom::path_to_polylines;

use crate::{GcodeError, GcodeSettings, MAX_PASSES, MAX_POWER, Writer};

/// One operation and the polylines its member shapes flatten to, in member order.
pub struct Block<'a> {
    pub operation: &'a Operation,
    pub contour: Vec<Contour>,
    /// The member shapes' cut paths, for strategies that consume regions rather than outlines.
    pub paths: Vec<kurbo::BezPath>,
    /// The member images, in membership order, for the Raster strategy.
    pub images: Vec<&'a stencilcraft_doc::RasterImage>,
}

/// One flattened path of a member shape: its points and whether it closes on itself.
pub struct Contour {
    pub points: Vec<(f64, f64)>,
    pub closed: bool,
}

impl<'a> Block<'a> {
    /// Flatten an operation's member shapes into contours, skipping hidden or missing shapes.
    pub fn from_operation(operation: &'a Operation, doc: &'a stencilcraft_doc::Document) -> Self {
        let mut contour = Vec::new();
        let mut paths = Vec::new();
        let mut images = Vec::new();
        for id in &operation.members {
            if let Some(image) = doc.get_image(*id) {
                images.push(image);
                continue;
            }
            let Some(shape) = doc.get_shape(*id).filter(|shape| !shape.hidden) else {
                continue;
            };
            let path = shape.cut_path().into_owned();
            for polyline in path_to_polylines(&path, stencilcraft_geom::DEFAULT_FLATTEN_STEPS) {
                contour.push(Contour {
                    points: polyline
                        .points
                        .iter()
                        .map(|point| (point.x, point.y))
                        .collect(),
                    closed: polyline.closed,
                });
            }
            paths.push(path);
        }
        Self {
            operation,
            contour,
            paths,
            images,
        }
    }
}

/// The export sink: the shared writer, the job settings and the warnings the prepare collected.
pub struct Sink<'w> {
    pub writer: &'w mut Writer,
    pub settings: &'w GcodeSettings,
    pub warnings: &'w mut Vec<String>,
    /// The S word chosen by `prepare` and used by the strategy bodies.
    pub power: u32,
}

/// The Laser tool driver: effective power, feed and passes, plus the contour strategies.
pub struct Laser;

impl Laser {
    /// Percent of [`MAX_POWER`] as an `S` word, rounded; a value that is not a finite 0..=100 is
    /// refused before the cast.
    fn scaled_power(percent: f64, operation: &str) -> Result<u32, DispatchError> {
        if !percent.is_finite() || !(0.0..=100.0).contains(&percent) {
            return Err(DispatchError::Failed(
                GcodeError::Invalid(format!(
                    "operation {operation}: power {percent} percent is outside 0..=100 or not finite"
                ))
                .to_string(),
            ));
        }
        let scaled = (percent / 100.0 * f64::from(MAX_POWER)).round();
        Ok(scaled.max(0.0) as u32)
    }
}

impl<'a, 'w> ToolDriver<Process, Strategy, Block<'a>, Sink<'w>> for Laser {
    fn tool(&self) -> Process {
        Process::Laser
    }

    fn prepare(&self, block: &Block<'a>, sink: &mut Sink<'w>) -> Result<(), DispatchError> {
        let op = block.operation;
        let settings = sink.settings;
        let failed =
            |message: String| DispatchError::Failed(GcodeError::Invalid(message).to_string());

        // Effective passes: operation value when above 1, else the export default; clamp above max.
        let mut passes = if op.settings.passes > 1 {
            op.settings.passes
        } else {
            settings.passes.max(1)
        };
        if passes > MAX_PASSES {
            sink.warnings.push(format!(
                "operation {}: {passes} passes clamped to {MAX_PASSES}",
                op.name
            ));
            passes = MAX_PASSES;
        }
        sink.writer
            .set_passes(passes)
            .map_err(|e| failed(format!("operation {}: {e}", op.name)))?;

        // Effective feed: operation speed at least 0.001; exactly 0 means not set; a set but
        // unusable value (above 0 and below 0.001) is an error naming the operation.
        let speed = op.settings.speed_mm_per_min;
        let feed = if speed == 0.0 {
            settings.feed_mm_per_min
        } else if speed >= 0.001 {
            speed
        } else {
            return Err(failed(format!(
                "operation {}: speed {speed} mm/min is set but below 0.001",
                op.name
            )));
        };
        sink.writer
            .set_feed(feed)
            .map_err(|e| failed(format!("operation {}: {e}", op.name)))?;

        // Effective power: operation percent above 0, else the old per-kind fallback.
        let power = if op.settings.power > 0.0 {
            Laser::scaled_power(op.settings.power, &op.name)?
        } else {
            match op.kind {
                stencilcraft_doc::OperationKind::Engrave => {
                    settings.engrave_power.unwrap_or(settings.power)
                }
                _ => settings.power,
            }
        };
        sink.power = power;

        if passes > 1 {
            sink.writer.comment(&format!(
                "{power} power, {passes} passes{}",
                if settings.ramp_power { ", ramped" } else { "" }
            ));
        }
        Ok(())
    }

    fn strategy(&self, strategy: Strategy) -> Option<&dyn StrategyEmit<Block<'a>, Sink<'w>>> {
        match strategy {
            Strategy::Line => Some(&Line),
            Strategy::Fill => Some(&crate::sweep_out::Fill),
            Strategy::Raster => Some(&crate::raster_out::Raster),
            Strategy::KissCut => Some(&KissCut),
            Strategy::DieCut => Some(&DieCut),
            _ => None,
        }
    }
}

/// Write every contour of the block at the sink's power.
pub(crate) fn trace<'a, 'w>(block: &Block<'a>, sink: &mut Sink<'w>) -> Result<(), DispatchError> {
    let power = sink.power;
    for contour in &block.contour {
        sink.writer
            .contour(&contour.points, contour.closed, power)
            .map_err(|e| DispatchError::Failed(GcodeError::Write(e.to_string()).to_string()))?;
    }
    Ok(())
}

macro_rules! trace_strategy {
    ($($name:ident),+ $(,)?) => {
        $(
            /// A strategy whose body traces the contours exactly as the legacy exporter did.
            pub struct $name;
            impl<'a, 'w> StrategyEmit<Block<'a>, Sink<'w>> for $name {
                fn emit(&self, block: &Block<'a>, sink: &mut Sink<'w>) -> Result<(), DispatchError> {
                    trace(block, sink)
                }
            }
        )+
    };
}

// Outline strategies trace exactly as the exporter on main does; Perforate is reported and
// skipped there, so it is not traced. Fill and Raster have their own bodies in sweep_out and
// raster_out.
trace_strategy!(Line, KissCut, DieCut);
