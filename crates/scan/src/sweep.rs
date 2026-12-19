//! Scan-line sweep fill (spec A): a region plus parameters become ordered
//! laser-on strokes with optional overscan.
//!
//! Line index parity decides the direction: with `bidirectional`, odd lines run
//! opposite to even lines, including empty lines in the count so the pattern is
//! deterministic.

use kurbo::{BezPath, PathEl, Point, Vec2};
use serde::{Deserialize, Serialize};

use crate::{
    MAX_SWEEP_EDGES, MAX_SWEEP_LINES, MAX_SWEEP_STROKES, MAX_SWEEP_WORK, Move, ScanError, ScanLine,
    check_level, check_range,
};

/// Parameters of a sweep fill, in millimetres and degrees.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SweepParams {
    /// Distance between neighbouring scan lines.
    pub line_interval_mm: f64,
    /// Scan direction, counter-clockwise from +X.
    pub angle_deg: f64,
    /// Alternate the travel direction of successive lines.
    pub bidirectional: bool,
    /// Run-up and run-out past the region's edge, laser off.
    pub overscan_mm: f64,
    /// Add a second family at `angle_deg + 90`.
    pub cross_hatch: bool,
    /// Curve flattening tolerance.
    pub flatten_tolerance_mm: f64,
}

impl Default for SweepParams {
    fn default() -> Self {
        Self {
            line_interval_mm: 0.1,
            angle_deg: 0.0,
            bidirectional: true,
            overscan_mm: 0.0,
            cross_hatch: false,
            flatten_tolerance_mm: 0.01,
        }
    }
}

impl SweepParams {
    /// Check every parameter against the spec A ranges.
    pub fn validate(&self) -> Result<(), ScanError> {
        check_range(self.line_interval_mm, 0.01, 10.0, "line_interval_mm")?;
        check_range(self.angle_deg, -360.0, 360.0, "angle_deg")?;
        check_range(self.overscan_mm, 0.0, 50.0, "overscan_mm")?;
        check_range(
            self.flatten_tolerance_mm,
            0.001,
            1.0,
            "flatten_tolerance_mm",
        )?;
        Ok(())
    }
}

/// One family of parallel scan lines.
struct FamilyPlan {
    offset0: f64,
    count: usize,
}

/// Sweep `path` into ordered scan lines. Only closed subpaths form a region;
/// open subpaths contribute nothing.
pub fn sweep(
    path: &BezPath,
    params: &SweepParams,
    max_level: u32,
) -> Result<Vec<ScanLine>, ScanError> {
    params.validate()?;
    check_level(max_level)?;

    check_flatten_budget(path, params.flatten_tolerance_mm)?;
    let rings = flatten_rings(path, params.flatten_tolerance_mm)?;
    if rings.is_empty() {
        return Ok(Vec::new());
    }

    let ring_edges = rings.iter().map(Vec::len).sum::<usize>();
    let first = family_plan(&rings, params, params.angle_deg)?;
    let second = if params.cross_hatch {
        family_plan(&rings, params, params.angle_deg + 90.0)?
    } else {
        None
    };

    let first_count = first.as_ref().map_or(0, |plan| plan.count);
    let second_count = second.as_ref().map_or(0, |plan| plan.count);
    let total_lines = first_count.saturating_add(second_count);
    if total_lines > MAX_SWEEP_LINES {
        return Err(ScanError::TooLarge(format!(
            "sweep needs {total_lines} lines, more than {MAX_SWEEP_LINES}"
        )));
    }
    let work = (total_lines as u64).saturating_mul(ring_edges as u64);
    if work > MAX_SWEEP_WORK {
        return Err(ScanError::TooLarge(format!(
            "sweep needs {work} line-edge tests, more than {MAX_SWEEP_WORK}"
        )));
    }

    let mut out = Vec::new();
    {
        let mut ctx = EmitCtx {
            params,
            max_level,
            out: &mut out,
            strokes: 0,
        };
        if let Some(plan) = first {
            emit_family(&rings, params.angle_deg, &plan, &mut ctx)?;
        }
        if let Some(plan) = second {
            emit_family(&rings, params.angle_deg + 90.0, &plan, &mut ctx)?;
        }
    }
    Ok(out)
}

/// Bound the work `kurbo::flatten` will do before it is called. Its subdivision count
/// grows with the control polygon's length over the tolerance (and saturates to
/// `usize::MAX` for absurd coordinates), so a huge curve would iterate long after the
/// edge cap stopped collecting points. Reject such a path up front.
fn check_flatten_budget(path: &BezPath, tolerance: f64) -> Result<(), ScanError> {
    let tolerance = tolerance.max(1e-6);
    let limit = (MAX_SWEEP_EDGES as f64) * (MAX_SWEEP_EDGES as f64);
    let mut current = Point::ZERO;
    let mut elements = 0usize;
    for element in path.elements() {
        elements = elements.saturating_add(1);
        if elements > MAX_SWEEP_EDGES {
            return Err(ScanError::TooLarge(format!(
                "geometry has more than {MAX_SWEEP_EDGES} elements"
            )));
        }
        match *element {
            PathEl::MoveTo(p) | PathEl::LineTo(p) => {
                check_point(p)?;
                current = p;
            }
            PathEl::QuadTo(control, end) => {
                check_point(control)?;
                check_point(end)?;
                let length = (control - current).hypot() + (end - control).hypot();
                check_curve_length(length, tolerance, limit)?;
                current = end;
            }
            PathEl::CurveTo(c1, c2, end) => {
                check_point(c1)?;
                check_point(c2)?;
                check_point(end)?;
                let length = (c1 - current).hypot() + (c2 - c1).hypot() + (end - c2).hypot();
                check_curve_length(length, tolerance, limit)?;
                current = end;
            }
            PathEl::ClosePath => {}
        }
    }
    Ok(())
}

fn check_point(p: Point) -> Result<(), ScanError> {
    if finite(p) {
        Ok(())
    } else {
        Err(ScanError::Param(
            "geometry has a non-finite coordinate".to_string(),
        ))
    }
}

fn check_curve_length(length: f64, tolerance: f64, limit: f64) -> Result<(), ScanError> {
    if !length.is_finite() || length / tolerance > limit {
        return Err(ScanError::TooLarge(format!(
            "a curve is too long to flatten within the edge budget ({length} mm at \
             tolerance {tolerance} mm)"
        )));
    }
    Ok(())
}

/// Flatten closed subpaths to rings, enforcing the edge cap while flattening.
fn flatten_rings(path: &BezPath, tolerance: f64) -> Result<Vec<Vec<Point>>, ScanError> {
    let mut rings: Vec<Vec<Point>> = Vec::new();
    let mut current: Vec<Point> = Vec::new();
    let mut edges = 0usize;
    let mut bad_geometry = false;
    let mut too_many_edges = false;

    kurbo::flatten(path.iter(), tolerance, |element| {
        if bad_geometry || too_many_edges {
            return;
        }
        match element {
            PathEl::MoveTo(p) => {
                if !finite(p) {
                    bad_geometry = true;
                    return;
                }
                current.clear();
                current.push(p);
            }
            PathEl::LineTo(p) => {
                if !finite(p) {
                    bad_geometry = true;
                    return;
                }
                if !current.is_empty() {
                    current.push(p);
                    edges += 1;
                    if edges > MAX_SWEEP_EDGES {
                        too_many_edges = true;
                    }
                }
            }
            PathEl::ClosePath => {
                if current.len() >= 3 {
                    edges += 1;
                    if edges > MAX_SWEEP_EDGES {
                        too_many_edges = true;
                    } else {
                        rings.push(std::mem::take(&mut current));
                    }
                } else {
                    current.clear();
                }
            }
            PathEl::QuadTo(..) | PathEl::CurveTo(..) => {}
        }
    });

    if bad_geometry {
        return Err(ScanError::Param(
            "geometry has a non-finite coordinate".to_string(),
        ));
    }
    if too_many_edges {
        return Err(ScanError::TooLarge(format!(
            "geometry has more than {MAX_SWEEP_EDGES} edges"
        )));
    }
    Ok(rings)
}

fn finite(p: Point) -> bool {
    p.x.is_finite() && p.y.is_finite()
}

fn direction(angle_deg: f64) -> Vec2 {
    let angle = angle_deg.to_radians();
    Vec2::new(angle.cos(), angle.sin())
}

fn normal(direction: Vec2) -> Vec2 {
    Vec2::new(-direction.y, direction.x)
}

/// The offsets and count for one scan family. Returns `None` for a zero-area
/// region.
fn family_plan(
    rings: &[Vec<Point>],
    params: &SweepParams,
    angle_deg: f64,
) -> Result<Option<FamilyPlan>, ScanError> {
    let d = direction(angle_deg);
    let n = normal(d);

    let mut min = f64::INFINITY;
    let mut max = f64::NEG_INFINITY;
    for ring in rings {
        for p in ring {
            let offset = p.to_vec2().dot(n);
            if !offset.is_finite() {
                return Err(ScanError::TooLarge(
                    "region offset is not finite".to_string(),
                ));
            }
            min = min.min(offset);
            max = max.max(offset);
        }
    }
    if !min.is_finite() || !max.is_finite() {
        return Ok(None);
    }

    let extent = max - min;
    if !extent.is_finite() {
        return Err(ScanError::TooLarge(
            "region extent is not finite".to_string(),
        ));
    }
    if extent <= 0.0 {
        return Ok(None);
    }

    let interval = params.line_interval_mm;
    let (offset0, count_f) = if extent < interval {
        ((min + max) / 2.0, 1.0)
    } else {
        let offset0 = min + interval / 2.0;
        let span = max - offset0;
        if !span.is_finite() || span < 0.0 {
            return Err(ScanError::TooLarge(
                "region extent is not finite".to_string(),
            ));
        }
        (offset0, (span / interval).floor() + 1.0)
    };
    if !offset0.is_finite() || !count_f.is_finite() || count_f < 0.0 {
        return Err(ScanError::TooLarge(
            "scan line count is not finite".to_string(),
        ));
    }
    if count_f > MAX_SWEEP_LINES as f64 {
        return Err(ScanError::TooLarge(format!(
            "sweep needs {count_f} lines, more than {MAX_SWEEP_LINES}"
        )));
    }
    let count = count_f as usize;
    Ok(Some(FamilyPlan { offset0, count }))
}

struct EmitCtx<'a> {
    params: &'a SweepParams,
    max_level: u32,
    out: &'a mut Vec<ScanLine>,
    strokes: usize,
}

fn emit_family(
    rings: &[Vec<Point>],
    angle_deg: f64,
    plan: &FamilyPlan,
    ctx: &mut EmitCtx<'_>,
) -> Result<(), ScanError> {
    let d = direction(angle_deg);
    let n = normal(d);

    for line_index in 0..plan.count {
        let offset = plan.offset0 + (line_index as f64) * ctx.params.line_interval_mm;
        let mut positions = Vec::new();
        for ring in rings {
            let n_points = ring.len();
            for (i, a) in ring.iter().enumerate() {
                let Some(&b) = ring.get((i + 1) % n_points) else {
                    continue;
                };
                let offset_a = a.to_vec2().dot(n);
                let offset_b = b.to_vec2().dot(n);
                let low = offset_a.min(offset_b);
                let high = offset_a.max(offset_b);
                if !(low <= offset && offset < high) {
                    continue;
                }
                let delta = offset_b - offset_a;
                if delta.abs() < 1e-12 {
                    continue;
                }
                let t = (offset - offset_a) / delta;
                let position_a = a.to_vec2().dot(d);
                let position_b = b.to_vec2().dot(d);
                let position = position_a + t * (position_b - position_a);
                if position.is_finite() {
                    positions.push(position);
                }
            }
        }
        positions.sort_by(f64::total_cmp);

        let reverse = ctx.params.bidirectional && line_index % 2 == 1;
        let pairs = positions.as_chunks::<2>().0;
        if reverse {
            for [first, second] in pairs.iter().rev() {
                ctx.emit_stroke(*second, *first, offset, d, n)?;
            }
        } else {
            for [first, second] in pairs {
                ctx.emit_stroke(*first, *second, offset, d, n)?;
            }
        }
    }
    Ok(())
}

impl EmitCtx<'_> {
    fn emit_stroke(
        &mut self,
        first: f64,
        second: f64,
        offset: f64,
        d: Vec2,
        n: Vec2,
    ) -> Result<(), ScanError> {
        if (second - first).abs() < 1e-9 {
            return Ok(());
        }

        self.strokes += 1;
        if self.strokes > MAX_SWEEP_STROKES {
            return Err(ScanError::TooLarge(format!(
                "sweep needs more than {MAX_SWEEP_STROKES} strokes"
            )));
        }

        let start = point_at(d, n, first, offset);
        let end = point_at(d, n, second, offset);
        let mut moves = Vec::with_capacity(4);

        if self.params.overscan_mm > 0.0 {
            let delta = end - start;
            let length = delta.hypot();
            if length <= 0.0 {
                return Ok(());
            }
            let unit = Vec2::new(delta.x / length, delta.y / length);
            let run_up = start - unit * self.params.overscan_mm;
            let run_out = end + unit * self.params.overscan_mm;
            moves.push(Move::Rapid(run_up));
            moves.push(Move::Feed {
                to: start,
                level: 0,
            });
            moves.push(Move::Feed {
                to: end,
                level: self.max_level,
            });
            moves.push(Move::Feed {
                to: run_out,
                level: 0,
            });
        } else {
            moves.push(Move::Rapid(start));
            moves.push(Move::Feed {
                to: end,
                level: self.max_level,
            });
        }

        self.out.push(ScanLine { moves });
        Ok(())
    }
}

fn point_at(d: Vec2, n: Vec2, position: f64, offset: f64) -> Point {
    Point::new(d.x * position + n.x * offset, d.y * position + n.y * offset)
}
