//! Sweep fill: the Fill strategy body and the shared conversion from scan lines to
//! writer moves.

use stencilcraft_dispatch::{DispatchError, StrategyEmit};
use stencilcraft_scan::sweep::{SweepParams, sweep};
use stencilcraft_scan::{Move as ScanStep, ScanLine};

use crate::laser::{Block, Sink};
use crate::{GcodeError, ScanMove};

/// Most scan lines one Fill operation may emit across all its member paths. Each
/// `sweep` call is bounded too; this bounds their sum before it is written.
pub const MAX_SCAN_LINES_PER_OPERATION: usize = 200_000;

/// The Fill strategy: sweep every member region into scan lines and write them.
pub struct Fill;

impl<'a, 'w> StrategyEmit<Block<'a>, Sink<'w>> for Fill {
    fn emit(&self, block: &Block<'a>, sink: &mut Sink<'w>) -> Result<(), DispatchError> {
        let op = block.operation;
        // A saved job with no Fill settings keeps tracing its outlines, as before the
        // sweep existed. Choosing Fill in the UI seeds the settings.
        let Some(settings) = op.settings.fill.clone() else {
            return crate::laser::trace(block, sink, "Fill");
        };
        crate::laser::warn_unburned_images(block, sink, "Fill");
        let params = settings.as_scan();
        let max_level = sink.power.max(1);
        let mut lines = Vec::new();
        let mut skipped = 0usize;
        for path in &block.paths {
            let more =
                sweep(path, &params, max_level).map_err(|e| failed(&op.name, e.to_string()))?;
            if more.is_empty() {
                skipped += 1;
                continue;
            }
            checked_extend(&mut lines, more, &op.name)?;
        }
        if skipped > 0 {
            sink.warnings.push(format!(
                "operation {}: Fill skipped {skipped} path(s) with no closed region",
                op.name
            ));
        }
        if lines.is_empty() {
            return Ok(());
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
        sink.stroke()?;
        sink.writer
            .scan_line(&moves)
            .map_err(|e| failed(name, GcodeError::Write(e.to_string()).to_string()))?;
    }
    Ok(())
}

pub(crate) fn failed(name: &str, message: String) -> DispatchError {
    DispatchError::Failed(GcodeError::Invalid(format!("operation {name}: {message}")).to_string())
}

/// Add one path's scan lines to the operation total, rejecting past the cap.
pub(crate) fn checked_extend(
    lines: &mut Vec<ScanLine>,
    more: Vec<ScanLine>,
    name: &str,
) -> Result<(), DispatchError> {
    let total = lines.len().saturating_add(more.len());
    if total > MAX_SCAN_LINES_PER_OPERATION {
        return Err(failed(
            name,
            format!("operation needs more than {MAX_SCAN_LINES_PER_OPERATION} scan lines"),
        ));
    }
    lines.extend(more);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{MAX_SCAN_LINES_PER_OPERATION, ScanLine, checked_extend};

    #[test]
    fn operation_line_cap_counts_every_member() {
        let empty = || ScanLine { moves: Vec::new() };
        let mut lines: Vec<ScanLine> = std::iter::repeat_with(empty)
            .take(MAX_SCAN_LINES_PER_OPERATION)
            .collect();
        assert!(
            checked_extend(&mut lines, vec![empty()], "fill").is_err(),
            "one line past the cap is rejected"
        );
        assert_eq!(lines.len(), MAX_SCAN_LINES_PER_OPERATION);
    }
}
