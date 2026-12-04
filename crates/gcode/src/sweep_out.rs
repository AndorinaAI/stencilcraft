//! Sweep fill: the Fill strategy body and the shared conversion from scan lines to
//! writer moves.

use stencilcraft_dispatch::{DispatchError, StrategyEmit};
use stencilcraft_scan::sweep::{SweepParams, sweep};
use stencilcraft_scan::{Move as ScanStep, ScanLine};

use crate::laser::{Block, Sink};
use crate::{GcodeError, ScanMove};

/// The Fill strategy: sweep every member region into scan lines and write them.
pub struct Fill;

impl<'a, 'w> StrategyEmit<Block<'a>, Sink<'w>> for Fill {
    fn emit(&self, block: &Block<'a>, sink: &mut Sink<'w>) -> Result<(), DispatchError> {
        let op = block.operation;
        let settings = op.settings.fill.clone().unwrap_or_default();
        let params = settings.as_scan();
        let max_level = sink.power.max(1);
        let mut lines = Vec::new();
        for path in &block.paths {
            lines.extend(
                sweep(path, &params, max_level).map_err(|e| failed(&op.name, e.to_string()))?,
            );
        }
        if lines.is_empty() {
            return crate::laser::trace(block, sink);
        }
        write_scan_lines(block, sink, &lines)
    }
}

/// Map the document's stored sweep parameters to the scan crate's.
pub trait AsScan {
    fn as_scan(&self) -> SweepParams;
}

impl AsScan for stencilcraft_doc::SweepSettings {
    fn as_scan(&self) -> SweepParams {
        SweepParams {
            line_interval_mm: self.line_interval_mm,
            angle_deg: self.angle_deg,
            bidirectional: self.bidirectional,
            overscan_mm: self.overscan_mm,
            cross_hatch: self.cross_hatch,
            flatten_tolerance_mm: self.flatten_tolerance_mm,
        }
    }
}

/// Convert scan lines to writer moves and write them. The scan level is the S word; a
/// zero-power operation emits geometry with the laser off.
pub(crate) fn write_scan_lines(
    block: &Block<'_>,
    sink: &mut Sink<'_>,
    lines: &[ScanLine],
) -> Result<(), DispatchError> {
    let name = &block.operation.name;
    for line in lines {
        let moves: Vec<ScanMove> = line
            .moves
            .iter()
            .map(|step| match step {
                ScanStep::Rapid(point) => ScanMove::Rapid {
                    to: (point.x, point.y),
                },
                ScanStep::Feed { to, level } => ScanMove::Feed {
                    to: (to.x, to.y),
                    power: if sink.power == 0 { 0 } else { *level },
                },
            })
            .collect();
        sink.writer
            .scan_line(&moves)
            .map_err(|e| failed(name, GcodeError::Write(e.to_string()).to_string()))?;
    }
    Ok(())
}

pub(crate) fn failed(name: &str, message: String) -> DispatchError {
    DispatchError::Failed(GcodeError::Invalid(format!("operation {name}: {message}")).to_string())
}
