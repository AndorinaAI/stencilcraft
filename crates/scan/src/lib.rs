//! Pure scan-line and raster algorithms for StencilCraft laser output.
//!
//! This crate has no document, UI or engine dependency. Callers pass millimetre
//! geometry and image data from untrusted documents and messages, so every
//! parameter is checked before use and every grid is bounded by the caps below.

#![forbid(unsafe_code)]

pub mod raster;
pub mod sweep;

use kurbo::Point;
use serde::{Deserialize, Serialize};

/// An invalid scan parameter, with the parameter name and value in the message.
#[derive(Debug, Clone, PartialEq, thiserror::Error)]
pub enum ScanError {
    #[error("invalid parameter: {0}")]
    Param(String),
    #[error("input too large: {0}")]
    TooLarge(String),
    #[error("bad image: {0}")]
    BadImage(String),
}

/// One motion of the head.
///
/// `Rapid` moves with the laser off. `Feed` moves at feed speed; `level` 0 means
/// the laser is off (an overscan run-up or run-out), and `level` n is the S word.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum Move {
    Rapid(Point),
    Feed { to: Point, level: u32 },
}

/// One scan line. The first move is always a `Rapid`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ScanLine {
    pub moves: Vec<Move>,
}

/// Largest power level accepted, equal to the G-code writer's maximum.
pub const MAX_LEVEL: u32 = 1000;

/// Most scan lines one sweep may produce; equal to the app's item cap.
pub const MAX_SWEEP_LINES: usize = 20_000;

/// Most polygon edges one sweep may consume; equal to the app's point cap.
pub const MAX_SWEEP_EDGES: usize = 500_000;

/// Most line-by-edge tests one sweep may perform.
pub const MAX_SWEEP_WORK: u64 = 25_000_000;

/// Most laser-on strokes one sweep may emit.
pub const MAX_SWEEP_STROKES: usize = 200_000;

/// Most image cells one raster may consume; equal to the raster decoder's pixel cap.
pub const MAX_RASTER_CELLS: u64 = 16_000_000;

/// Most source pixels one raster call may read, whatever the target grid.
pub const MAX_RASTER_SOURCE_PIXELS: u64 = MAX_RASTER_CELLS;

/// Most raster scan lines one image may produce.
pub const MAX_RASTER_LINES: usize = 20_000;

/// Most laser-on runs one raster may emit.
pub const MAX_RASTER_RUNS: usize = 1_000_000;

/// `value` must be finite and within `[min, max]`.
#[allow(dead_code)] // consumed by the sweep and raster plans (06-03/06-04)
pub(crate) fn check_range(value: f64, min: f64, max: f64, what: &str) -> Result<f64, ScanError> {
    if !value.is_finite() || value < min || value > max {
        return Err(ScanError::Param(format!(
            "{what} must be finite and between {min} and {max} (got {value})"
        )));
    }
    Ok(value)
}

/// `max_level` must be a power level in `1..=MAX_LEVEL`.
#[allow(dead_code)] // consumed by the sweep and raster plans (06-03/06-04)
pub(crate) fn check_level(max_level: u32) -> Result<u32, ScanError> {
    if max_level == 0 || max_level > MAX_LEVEL {
        return Err(ScanError::Param(format!(
            "max level must be between 1 and {MAX_LEVEL} (got {max_level})"
        )));
    }
    Ok(max_level)
}
