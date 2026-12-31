//! Freehand and Smooth Freehand drawing, following Silhouette Studio: the stroke follows the
//! pointer until release and closes when it ends on its start. Freehand keeps the stroke's
//! shape (dropping points that add nothing); Smooth Freehand simplifies it further and passes a
//! smooth curve through what is left, so it has no sharp angles. Straight spans drawn while
//! holding Shift stay straight in both Freehand and Smooth Freehand.

use std::borrow::Cow;
use std::collections::BTreeSet;

use craft_behavior::kurbo::PathEl;
use stencilcraft_geom::{BezPath, Point};

use crate::click_draw::{constrain_45, curve_through, polyline};

/// The most samples one stroke keeps, so a long scribble stays bounded.
pub const MAX_SAMPLES: usize = 20_000;

/// Simplification tolerance in screen pixels for freehand strokes.
pub const SIMPLIFY_PX: f64 = 0.75;

/// Auto-close radius in screen pixels when closing a freehand stroke on its start.
pub const AUTO_CLOSE_RADIUS_PX: f64 = 16.0;

const CONSTRAINED_EPS: f64 = 1e-6;

/// How a live straight segment is constrained while `Shift` is held.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StraightMode {
    /// Freehand drawing (no straight-line constraint).
    Off,
    /// Straight segment from the last committed point to the exact pointer position.
    Free,
    /// Straight segment snapped to 45-degree increments (0/45/90/...).
    Snap45,
}

fn constrain_point(anchor: Point, at: Point, mode: StraightMode) -> Point {
    match mode {
        StraightMode::Off | StraightMode::Free => at,
        StraightMode::Snap45 => constrain_45(anchor, at),
    }
}

fn sanitize_non_negative(value: f64) -> f64 {
    if value.is_finite() {
        value.max(0.0)
    } else {
        0.0
    }
}

/// Auto-close readiness for a freehand stroke relative to its start point.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CloseState {
    /// Auto-close is disabled or the stroke has not left its start yet.
    Inactive,
    /// The stroke has left its start and will close if it returns in range.
    Armed,
    /// Releasing now will close the stroke onto its start point.
    Ready,
}

/// Result of previewing a freehand stroke before release.
#[derive(Clone, Debug, PartialEq)]
pub struct Preview {
    pub path: BezPath,
    pub close_state: CloseState,
}

fn max_distance_from_first(points: &[Point], extra: Option<Point>) -> f64 {
    let Some(first) = points.first() else {
        return 0.0;
    };
    points
        .iter()
        .copied()
        .chain(extra)
        .map(|p| (p - *first).hypot())
        .filter(|d| d.is_finite())
        .fold(0.0_f64, f64::max)
}

fn point_at(points: &[Point], live_end: Option<Point>, index: usize) -> Option<Point> {
    if index < points.len() {
        points.get(index).copied()
    } else if index == points.len() {
        live_end
    } else {
        None
    }
}

fn trimmed_len_for_close(
    points: &[Point],
    live_end: Option<Point>,
    base_tolerance: f64,
    close_radius: f64,
    max_dist: f64,
) -> Option<usize> {
    let n = points.len() + usize::from(live_end.is_some());
    if close_radius <= 0.0 || n < 4 || max_dist <= close_radius * 0.25 {
        return None;
    }
    let first = point_at(points, live_end, 0)?;
    let last = point_at(points, live_end, n.checked_sub(1)?)?;
    if (last - first).hypot() > close_radius.min(max_dist * 0.5) {
        return None;
    }
    // Only trim tiny trailing hooks right on top of the start so a larger close radius
    // does not chew off the final closing arc.
    let hook_radius = close_radius
        .min(max_dist * 0.25)
        .min((base_tolerance * 4.0).max(close_radius * 0.25));
    let mut trimmed_len = n;
    while trimmed_len > 3
        && point_at(points, live_end, trimmed_len - 1)
            .is_some_and(|p| (p - first).hypot() <= hook_radius)
    {
        trimmed_len -= 1;
    }
    Some(trimmed_len)
}

#[derive(Clone, Copy)]
struct StraightSpans<'a> {
    edges: &'a BTreeSet<usize>,
    pending: bool,
    points_len: usize,
}

impl StraightSpans<'_> {
    fn edge(self, edge_index: usize) -> bool {
        self.edges.contains(&edge_index)
            || (self.pending && self.points_len > 0 && edge_index == self.points_len - 1)
    }

    fn touches_vertex(self, vertex_index: usize) -> bool {
        self.edge(vertex_index) || (vertex_index > 0 && self.edge(vertex_index - 1))
    }
}

fn closes_after_trimming(
    points: &[Point],
    live_end: Option<Point>,
    smooth: bool,
    base_tolerance: f64,
    close_radius: f64,
    max_dist: f64,
    straight: StraightSpans<'_>,
) -> bool {
    let Some(trimmed_len) =
        trimmed_len_for_close(points, live_end, base_tolerance, close_radius, max_dist)
    else {
        return false;
    };
    let (Some(first), Some(last)) = (
        point_at(points, live_end, 0),
        point_at(points, live_end, trimmed_len - 1),
    ) else {
        return false;
    };
    let tolerance = if smooth {
        base_tolerance * 8.0
    } else {
        base_tolerance
    };
    (1..trimmed_len - 1).any(|i| {
        let tol = if straight.touches_vertex(i) {
            CONSTRAINED_EPS
        } else {
            tolerance
        };
        point_at(points, live_end, i).is_some_and(|p| distance_to_segment(p, first, last) > tol)
    })
}

fn finalize_points(
    points: &[Point],
    smooth: bool,
    base_tolerance: f64,
    close_radius: f64,
    max_dist: f64,
) -> Option<(Vec<Point>, bool)> {
    let trimmed_len = trimmed_len_for_close(points, None, base_tolerance, close_radius, max_dist);
    let closed_candidate = trimmed_len.is_some();
    let pts = trimmed_len.map_or(points, |len| points.get(..len).unwrap_or(points));
    let tolerance = if smooth {
        base_tolerance * 8.0
    } else {
        base_tolerance
    };
    let mut kept = simplify(pts, tolerance);
    // Simplifying always keeps the first sample; on a closed loop that start is just a
    // seam, so drop it when the loop passes close enough without it.
    if closed_candidate
        && kept.len() > 4
        && let (Some(start), Some(before), Some(after)) = (kept.first(), kept.last(), kept.get(1))
        && distance_to_segment(*start, *before, *after) <= tolerance
    {
        kept.remove(0);
    }
    if kept.len() < 2 {
        return None;
    }
    let closed = closed_candidate && kept.len() >= 3;
    Some((kept, closed))
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Stroke {
    pub points: Vec<Point>,
    constrained_end: Option<Point>,
    straight_edges: BTreeSet<usize>,
    /// Whether the stroke stays open after mouse release to chain more segments while `Shift` is held.
    pub chaining: bool,
}

impl Stroke {
    fn active_constrained_end(&self) -> Option<Point> {
        if self.points.len() >= MAX_SAMPLES {
            return None;
        }
        let end = self.constrained_end?;
        if !(end.x.is_finite() && end.y.is_finite()) {
            return None;
        }
        self.points
            .last()
            .is_none_or(|last| (end - *last).hypot() > CONSTRAINED_EPS)
            .then_some(end)
    }

    /// Clear any unclicked or pending straight-segment preview endpoint.
    pub fn clear_constrained(&mut self) {
        self.constrained_end = None;
    }

    /// Pop the last committed vertex and clear any preview endpoint.
    /// Returns `true` if at least one point remains in the stroke.
    pub fn undo_last_point(&mut self) -> bool {
        self.constrained_end = None;
        self.points.pop();
        self.straight_edges.retain(|&i| i + 1 < self.points.len());
        !self.points.is_empty()
    }

    /// Commit any pending straight-segment endpoint onto the stroke samples.
    pub fn commit_constrained(&mut self) {
        let end = self.active_constrained_end();
        self.constrained_end = None;
        if let Some(end) = end {
            if let Some(edge_index) = self.points.len().checked_sub(1) {
                self.straight_edges.insert(edge_index);
            }
            self.points.push(end);
        }
    }

    /// Add a pointer sample, skipping ones closer than `min_step` (mm) to the last.
    pub fn push(&mut self, at: Point, min_step: f64) {
        self.commit_constrained();
        if !(at.x.is_finite() && at.y.is_finite()) || self.points.len() >= MAX_SAMPLES {
            return;
        }
        let min_step = sanitize_non_negative(min_step);
        if self
            .points
            .last()
            .is_some_and(|last| (at - *last).hypot() < min_step)
        {
            return;
        }
        self.points.push(at);
    }

    /// Update the stroke with a pointer position, either drawing freehand (`Off`),
    /// stretching a straight segment to the exact cursor (`Free`), or snapping to 45 degrees (`Snap45`).
    pub fn update_pointer(&mut self, at: Point, min_step: f64, mode: StraightMode) {
        if !(at.x.is_finite() && at.y.is_finite()) {
            if mode == StraightMode::Off {
                self.commit_constrained();
            }
            return;
        }
        if mode == StraightMode::Off {
            self.chaining = false;
            self.commit_constrained();
            self.push(at, min_step);
            return;
        }
        let Some(&anchor) = self.points.last() else {
            self.push(at, min_step);
            return;
        };
        if self.points.len() >= MAX_SAMPLES {
            self.constrained_end = None;
            return;
        }
        let snapped = constrain_point(anchor, at, mode);
        if snapped.x.is_finite() && snapped.y.is_finite() {
            self.constrained_end = Some(snapped);
        }
    }

    /// Update the live hover rubber-band preview while chaining segments with `Shift` held.
    pub fn update_chained_preview(&mut self, at: Option<Point>, mode: StraightMode) {
        if mode == StraightMode::Off {
            self.constrained_end = None;
            return;
        }
        if let Some(at) = at {
            self.update_pointer(at, 0.0, mode);
        } else {
            self.constrained_end = None;
        }
    }

    /// Finalize the stroke endpoint on release and commit any pending constrained segment.
    pub fn end_at(&mut self, at: Option<Point>, mode: StraightMode) {
        if let Some(at) = at {
            self.update_pointer(at, 0.0, mode);
        }
        self.commit_constrained();
    }

    /// Preview the stroke geometry and auto-close state for an optional live pointer `end`.
    /// Shares the same finalization rules and [`MAX_SAMPLES`] cap as [`Self::push`] and
    /// [`Self::finish`], so the indicator only reports `Ready` when releasing produces a closed
    /// path.
    pub fn preview(
        &self,
        end: Option<Point>,
        smooth: bool,
        tolerance: f64,
        close_radius: f64,
    ) -> Preview {
        let base_tolerance = sanitize_non_negative(tolerance);
        let close_radius = sanitize_non_negative(close_radius);
        let Some(first) = self.points.first().copied() else {
            return Preview {
                path: BezPath::new(),
                close_state: CloseState::Inactive,
            };
        };
        let constrained_active = self.constrained_end.is_some();
        let live_end = if constrained_active {
            self.active_constrained_end()
        } else {
            (self.points.len() < MAX_SAMPLES)
                .then_some(end)
                .flatten()
                .filter(|p| p.x.is_finite() && p.y.is_finite())
        };
        let max_dist = max_distance_from_first(&self.points, live_end);
        let close_state = if close_radius <= 0.0 || max_dist <= close_radius * 0.25 {
            CloseState::Inactive
        } else {
            let prospective_len = self.points.len() + usize::from(live_end.is_some());
            let check_end = live_end.or_else(|| self.points.last().copied());
            let in_range = prospective_len >= 4
                && check_end
                    .is_some_and(|e| (e - first).hypot() <= close_radius.min(max_dist * 0.5));
            if !in_range {
                CloseState::Armed
            } else if closes_after_trimming(
                &self.points,
                live_end,
                smooth,
                base_tolerance,
                close_radius,
                max_dist,
                StraightSpans {
                    edges: &self.straight_edges,
                    pending: constrained_active && live_end.is_some(),
                    points_len: self.points.len(),
                },
            ) {
                CloseState::Ready
            } else {
                CloseState::Armed
            }
        };
        let path = if close_state == CloseState::Ready || (constrained_active && live_end.is_some())
        {
            let mut preview_pts = self.points.clone();
            if let Some(end) = live_end
                && preview_pts
                    .last()
                    .is_none_or(|last| (end - *last).hypot() > CONSTRAINED_EPS)
            {
                preview_pts.push(end);
            }
            polyline(&preview_pts, close_state == CloseState::Ready)
        } else {
            polyline(&self.points, false)
        };
        Preview { path, close_state }
    }

    /// Whether the stroke has moved meaningfully away from its start point relative to `close_radius`.
    #[cfg(test)]
    pub fn has_left_start(&self, close_radius: f64) -> bool {
        !matches!(
            self.preview(None, false, 0.1, close_radius).close_state,
            CloseState::Inactive
        )
    }

    /// Whether the stroke's current end is in range to close on its start.
    #[cfg(test)]
    pub fn can_close(&self, close_radius: f64) -> bool {
        self.preview(None, false, 0.1, close_radius).close_state == CloseState::Ready
    }

    /// The finished path: `tolerance` (mm) is how far the result may stray from the samples;
    /// the stroke closes when its end is within `close_radius` (mm) of its start after leaving it.
    /// `None` when the stroke is too short to be a line.
    pub fn finish(&self, smooth: bool, tolerance: f64, close_radius: f64) -> Option<BezPath> {
        let base_tolerance = sanitize_non_negative(tolerance);
        let close_radius = sanitize_non_negative(close_radius);
        let pending_end = self.active_constrained_end();
        let pending_straight = pending_end.is_some();
        let points: Cow<'_, [Point]> = if let Some(end) = pending_end {
            let mut combined = Vec::with_capacity(self.points.len() + 1);
            combined.extend_from_slice(&self.points);
            combined.push(end);
            Cow::Owned(combined)
        } else {
            Cow::Borrowed(&self.points)
        };
        let max_dist = max_distance_from_first(&points, None);
        if self.straight_edges.is_empty() && !pending_straight {
            let (kept, closed) =
                finalize_points(&points, smooth, base_tolerance, close_radius, max_dist)?;
            return Some(if smooth {
                curve_through(&kept, closed)
            } else {
                polyline(&kept, closed)
            });
        }
        let straight = StraightSpans {
            edges: &self.straight_edges,
            pending: pending_straight,
            points_len: self.points.len(),
        };
        let trimmed_len =
            trimmed_len_for_close(&points, None, base_tolerance, close_radius, max_dist);
        let closed = trimmed_len.is_some()
            && closes_after_trimming(
                &self.points,
                pending_end,
                smooth,
                base_tolerance,
                close_radius,
                max_dist,
                straight,
            );
        let pts = if closed {
            trimmed_len.map_or(points.as_ref(), |len| {
                points.get(..len).unwrap_or(points.as_ref())
            })
        } else {
            points.as_ref()
        };
        if pts.len() < 2 {
            return None;
        }
        let run_tolerance = if smooth {
            base_tolerance * 8.0
        } else {
            base_tolerance
        };
        let mut path = BezPath::new();
        if closed {
            let n = pts.len();
            let is_straight_ring_edge = |e: usize| straight.edge(e);
            let Some(closing_straight) = (0..n).rev().find(|&e| is_straight_ring_edge(e)) else {
                let (kept, closed) =
                    finalize_points(&points, smooth, base_tolerance, close_radius, max_dist)?;
                return Some(if smooth {
                    curve_through(&kept, closed)
                } else {
                    polyline(&kept, closed)
                });
            };
            let start = (closing_straight + 1) % n;
            path.move_to(pts[start]);
            let mut step = 0usize;
            while step < n {
                let e = (start + step) % n;
                if is_straight_ring_edge(e) {
                    if step + 1 < n {
                        path.line_to(pts[(e + 1) % n]);
                    }
                    step += 1;
                    continue;
                }
                let mut run_pts = vec![pts[e]];
                while step < n && !is_straight_ring_edge((start + step) % n) {
                    let next_v = (start + step + 1) % n;
                    run_pts.push(pts[next_v]);
                    step += 1;
                }
                let mut kept_run = simplify(&run_pts, run_tolerance);
                if kept_run.len() == 2
                    && run_pts.len() >= 3
                    && let (Some(&first_run), Some(&last_run)) = (run_pts.first(), run_pts.last())
                    && (0..n)
                        .filter(|&edge| is_straight_ring_edge(edge))
                        .flat_map(|edge| [pts[edge], pts[(edge + 1) % n]])
                        .all(|p| distance_to_segment(p, first_run, last_run) <= CONSTRAINED_EPS)
                    && let Some((best_point, best_dist)) = run_pts[1..run_pts.len() - 1]
                        .iter()
                        .copied()
                        .map(|p| (p, distance_to_segment(p, first_run, last_run)))
                        .filter(|(_, d)| d.is_finite())
                        .max_by(|a, b| a.1.total_cmp(&b.1))
                    && best_dist > CONSTRAINED_EPS
                {
                    kept_run = vec![first_run, best_point, last_run];
                }
                let seg = if smooth {
                    curve_through(&kept_run, false)
                } else {
                    polyline(&kept_run, false)
                };
                for el in seg.elements() {
                    if !matches!(el, PathEl::MoveTo(_)) {
                        path.push(*el);
                    }
                }
            }
            path.close_path();
            return Some(path);
        }
        path.move_to(pts[0]);
        let mut i = 0usize;
        let last_edge = pts.len() - 1;
        while i < last_edge {
            if straight.edge(i) {
                path.line_to(pts[i + 1]);
                i += 1;
                continue;
            }
            let start = i;
            let mut end_idx = i + 1;
            while end_idx < last_edge && !straight.edge(end_idx) {
                end_idx += 1;
            }
            let kept_run = simplify(&pts[start..=end_idx], run_tolerance);
            let seg = if smooth {
                curve_through(&kept_run, false)
            } else {
                polyline(&kept_run, false)
            };
            for el in seg.elements() {
                if !matches!(el, PathEl::MoveTo(_)) {
                    path.push(*el);
                }
            }
            i = end_idx;
        }
        Some(path)
    }
}

/// Ramer–Douglas–Peucker: the fewest points (keeping both ends) whose polyline stays within
/// `tolerance` of the original. Iterative, so a long stroke cannot overflow the stack.
pub fn simplify(points: &[Point], tolerance: f64) -> Vec<Point> {
    let n = points.len();
    if n <= 2 {
        return points.to_vec();
    }
    let mut keep = vec![false; n];
    keep[0] = true;
    keep[n - 1] = true;
    let mut spans = vec![(0usize, n - 1)];
    while let Some((a, b)) = spans.pop() {
        let (Some(pa), Some(pb)) = (points.get(a), points.get(b)) else {
            continue;
        };
        let mut farthest = None;
        let mut worst = tolerance;
        for (i, p) in points.iter().enumerate().take(b).skip(a + 1) {
            let d = distance_to_segment(*p, *pa, *pb);
            if d > worst {
                worst = d;
                farthest = Some(i);
            }
        }
        if let Some(i) = farthest {
            if let Some(flag) = keep.get_mut(i) {
                *flag = true;
            }
            spans.push((a, i));
            spans.push((i, b));
        }
    }
    points
        .iter()
        .zip(keep)
        .filter_map(|(p, k)| k.then_some(*p))
        .collect()
}

fn distance_to_segment(p: Point, a: Point, b: Point) -> f64 {
    let ab = b - a;
    let len2 = ab.hypot2();
    if len2 == 0.0 {
        return (p - a).hypot();
    }
    let t = ((p - a).dot(ab) / len2).clamp(0.0, 1.0);
    (p - (a + ab * t)).hypot()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn stroke(points: impl IntoIterator<Item = (f64, f64)>) -> Stroke {
        let mut s = Stroke::default();
        for (x, y) in points {
            s.push(Point::new(x, y), 0.0);
        }
        s
    }

    #[test]
    fn a_straight_scribble_simplifies_to_its_ends() {
        let s = stroke((0..=100).map(|i| (f64::from(i), 0.001 * f64::from(i % 2))));
        let path = s.finish(false, 0.1, 1.0).expect("line");
        assert_eq!(path.elements().len(), 2, "{path:?}");
    }

    #[test]
    fn ending_on_the_start_closes_the_shape() {
        let square = [
            (0.0, 0.0),
            (10.0, 0.0),
            (10.0, 10.0),
            (0.0, 10.0),
            (0.3, 0.2),
        ];
        let path = stroke(square).finish(false, 0.1, 1.0).expect("square");
        assert!(
            path.elements()
                .last()
                .is_some_and(|e| e.end_point().is_none()),
            "closed"
        );
        let open = stroke(square.iter().copied().take(4))
            .finish(false, 0.1, 1.0)
            .expect("open");
        assert!(
            open.elements()
                .last()
                .is_some_and(|e| e.end_point().is_some()),
            "open"
        );
    }

    #[test]
    fn smooth_freehand_is_made_of_curves_through_kept_points() {
        let zigzag = (0..=40).map(|i| {
            let x = f64::from(i);
            (x, if i % 10 < 5 { x % 5.0 } else { 5.0 - x % 5.0 })
        });
        let path = stroke(zigzag).finish(true, 0.1, 0.5).expect("smooth");
        assert!(path.segments().count() >= 2);
        for segment in path.segments() {
            let cubic = segment.to_cubic();
            assert!(
                cubic.p1 != cubic.p0 || cubic.p2 != cubic.p3,
                "every segment is a curve with handles: {cubic:?}"
            );
        }
    }

    #[test]
    fn samples_are_bounded_and_hostile_points_are_dropped() {
        let mut s = Stroke::default();
        s.push(Point::new(f64::NAN, 0.0), 0.0);
        s.push(Point::new(0.0, 0.0), f64::NAN);
        s.push(Point::new(0.0, 0.1), 1.0);
        assert_eq!(s.points.len(), 1, "NaN and too-close samples skipped");
        for i in 0..(MAX_SAMPLES + 50) {
            s.push(Point::new(i as f64, 0.0), 0.0);
        }
        assert_eq!(s.points.len(), MAX_SAMPLES);
        assert!(Stroke::default().finish(true, 0.1, 1.0).is_none());
        assert!(stroke([(1.0, 1.0)]).finish(false, 0.1, 1.0).is_none());
        let _ = s.finish(true, f64::INFINITY, f64::NAN);
    }

    #[test]
    fn short_open_stroke_inside_close_radius_stays_open() {
        let dash = stroke([(0.0, 0.0), (1.0, 0.2), (2.0, 0.1), (3.0, 0.0), (3.5, 0.0)]);
        assert!(!dash.has_left_start(16.0));
        assert!(!dash.can_close(16.0));
        let path = dash.finish(false, 0.1, 16.0).expect("dash");
        assert!(
            path.elements()
                .last()
                .is_some_and(|e| e.end_point().is_some()),
            "short dash inside close radius must stay open"
        );
    }

    #[test]
    fn loop_returning_within_close_radius_closes_without_eating_the_arc() {
        let radius = 20.0;
        let close_radius = 16.0;
        let start = Point::new(radius, 0.0);
        let mut s = Stroke::default();
        let steps = 60;
        // Stop about 10 mm before closing (inside 16 mm close radius, outside old 8 mm radius).
        let end_angle = std::f64::consts::TAU - 0.5;
        for i in 0..=steps {
            let a = end_angle * f64::from(i) / f64::from(steps);
            s.push(Point::new(radius * a.cos(), radius * a.sin()), 0.0);
        }
        let last = *s.points.last().expect("last point");
        let gap = (last - start).hypot();
        assert!(gap > 8.0 && gap < close_radius, "gap={gap}");
        assert!(s.has_left_start(close_radius));
        assert!(s.can_close(close_radius));

        let path = s.finish(false, 0.1, close_radius).expect("closed arc");
        assert!(
            path.elements()
                .last()
                .is_some_and(|e| e.end_point().is_none()),
            "arc returning within close radius should close"
        );
        // Ensure the last arc sample was preserved rather than popped by the full 16 mm radius.
        let kept_end = path
            .elements()
            .iter()
            .rev()
            .find_map(|e| e.end_point())
            .expect("last endpoint");
        assert!(
            (kept_end - last).hypot() < 2.0,
            "closing arc was trimmed too aggressively: kept_end={kept_end:?}, last={last:?}"
        );
    }

    #[test]
    fn small_loop_closes_when_it_returns_to_start() {
        let radius = 6.0; // 12 mm diameter, smaller than close_radius = 16 mm
        let mut s = Stroke::default();
        for i in 0..=24 {
            let a = (std::f64::consts::TAU * 0.94) * f64::from(i) / 24.0;
            s.push(Point::new(radius * a.cos(), radius * a.sin()), 0.0);
        }
        assert!(s.has_left_start(16.0));
        assert!(s.can_close(16.0));
        let closed = s.finish(false, 0.1, 16.0).expect("small closed loop");
        assert!(
            closed
                .elements()
                .last()
                .is_some_and(|e| e.end_point().is_none()),
            "small loop should close with auto-close enabled"
        );

        assert!(!s.can_close(0.0));
        let open = s.finish(false, 0.1, 0.0).expect("small open loop");
        assert!(
            open.elements()
                .last()
                .is_some_and(|e| e.end_point().is_some()),
            "auto-close disabled should leave small loop open"
        );
    }

    fn is_closed(path: &BezPath) -> bool {
        path.elements()
            .last()
            .is_some_and(|e| e.end_point().is_none())
    }

    #[test]
    fn preview_readiness_matches_release_closure_across_cases() {
        let mut s = Stroke::default();
        assert_eq!(
            s.preview(None, false, SIMPLIFY_PX, AUTO_CLOSE_RADIUS_PX)
                .close_state,
            CloseState::Inactive
        );
        s.push(Point::new(0.0, 0.0), 0.0);
        s.push(Point::new(2.0, 0.0), 0.0);
        assert_eq!(
            s.preview(None, false, SIMPLIFY_PX, AUTO_CLOSE_RADIUS_PX)
                .close_state,
            CloseState::Inactive
        );
        s.push(Point::new(20.0, 0.0), 0.0);
        assert_eq!(
            s.preview(None, false, SIMPLIFY_PX, AUTO_CLOSE_RADIUS_PX)
                .close_state,
            CloseState::Armed
        );
        s.push(Point::new(20.0, 20.0), 0.0);
        assert_eq!(
            s.preview(None, false, SIMPLIFY_PX, AUTO_CLOSE_RADIUS_PX)
                .close_state,
            CloseState::Armed
        );
        assert_eq!(
            s.preview(
                Some(Point::new(1.0, 1.0)),
                false,
                SIMPLIFY_PX,
                AUTO_CLOSE_RADIUS_PX
            )
            .close_state,
            CloseState::Ready
        );
        assert_eq!(
            s.preview(Some(Point::new(1.0, 1.0)), false, SIMPLIFY_PX, 0.0)
                .close_state,
            CloseState::Inactive
        );

        let check = |pts: &[(f64, f64)], end: Option<(f64, f64)>, smooth: bool, radius: f64| {
            let s = stroke(pts.iter().copied());
            let end_pt = end.map(|(x, y)| Point::new(x, y));
            let preview = s.preview(end_pt, smooth, SIMPLIFY_PX, radius);
            let mut released = s.clone();
            if let Some(p) = end_pt {
                released.push(p, 0.0);
            }
            let finished_closed = released
                .finish(smooth, SIMPLIFY_PX, radius)
                .is_some_and(|p| is_closed(&p));
            assert_eq!(
                preview.close_state == CloseState::Ready,
                finished_closed,
                "preview vs release mismatch for smooth={smooth}, radius={radius}, pts={pts:?}, end={end:?}"
            );
            assert_eq!(
                is_closed(&preview.path),
                finished_closed,
                "preview path topology mismatch for smooth={smooth}, radius={radius}"
            );
        };

        // Open dash inside close radius.
        check(
            &[(0.0, 0.0), (1.0, 0.2), (2.0, 0.1), (3.0, 0.0)],
            Some((3.5, 0.0)),
            false,
            AUTO_CLOSE_RADIUS_PX,
        );
        // Three samples + release sample forming a closed triangle.
        check(
            &[(0.0, 0.0), (20.0, 0.0), (0.0, 8.0)],
            Some((0.0, 8.0)),
            false,
            AUTO_CLOSE_RADIUS_PX,
        );
        // Narrow Smooth Freehand loop simplified to two points (open).
        check(
            &[(0.0, 0.0), (4.0, 0.0), (4.0, 8.0), (0.0, 8.0)],
            Some((0.0, 0.0)),
            true,
            AUTO_CLOSE_RADIUS_PX,
        );
        // Smooth Freehand closed circle (interior point exceeds 8x tolerance).
        let circle: Vec<(f64, f64)> = (0..24)
            .map(|i| {
                let a = std::f64::consts::TAU * 0.94 * f64::from(i) / 24.0;
                (20.0 * a.cos(), 20.0 * a.sin())
            })
            .collect();
        check(&circle, Some((20.0, 0.0)), true, AUTO_CLOSE_RADIUS_PX);
        // Auto-close disabled.
        check(
            &[(0.0, 0.0), (20.0, 0.0), (20.0, 20.0), (0.0, 20.0)],
            Some((0.0, 1.0)),
            false,
            0.0,
        );
    }

    #[test]
    fn capped_stroke_ignores_live_end_in_both_state_and_preview_geometry() {
        // Capped stroke ending far from start with live end near start -> Armed, open path.
        let mut far_tail = Stroke::default();
        for i in 0..MAX_SAMPLES {
            far_tail.push(Point::new(i as f64, 0.0), 0.0);
        }
        assert_eq!(far_tail.points.len(), MAX_SAMPLES);
        let far_preview = far_tail.preview(
            Some(Point::new(0.0, 0.0)),
            false,
            SIMPLIFY_PX,
            AUTO_CLOSE_RADIUS_PX,
        );
        assert_eq!(far_preview.close_state, CloseState::Armed);
        assert!(!is_closed(&far_preview.path));

        // Capped stroke ending near start with live end moved far away -> Ready, closed path,
        // and preview geometry must not include the rejected live endpoint.
        let mut near_tail = Stroke::default();
        for i in 0..MAX_SAMPLES {
            let a = std::f64::consts::TAU * (i as f64) / (MAX_SAMPLES as f64);
            near_tail.push(Point::new(30.0 * a.cos(), 30.0 * a.sin()), 0.0);
        }
        assert_eq!(near_tail.points.len(), MAX_SAMPLES);
        let rejected = Point::new(500.0, 500.0);
        let near_preview =
            near_tail.preview(Some(rejected), false, SIMPLIFY_PX, AUTO_CLOSE_RADIUS_PX);
        assert_eq!(near_preview.close_state, CloseState::Ready);
        assert!(is_closed(&near_preview.path));
        assert!(
            near_preview
                .path
                .elements()
                .iter()
                .filter_map(|e| e.end_point())
                .all(|p| p.x < 100.0 && p.y < 100.0),
            "capped preview path must not include the live endpoint"
        );
    }

    #[test]
    fn narrow_smooth_loop_does_not_promise_closure_when_finish_stays_open() {
        let s = stroke([(0.0, 0.0), (4.0, 0.0), (4.0, 8.0), (0.0, 8.0), (0.0, 0.0)]);
        let preview = s.preview(None, true, SIMPLIFY_PX, AUTO_CLOSE_RADIUS_PX);
        assert_eq!(preview.close_state, CloseState::Armed);
        assert!(!is_closed(&preview.path));
        let finished = s
            .finish(true, SIMPLIFY_PX, AUTO_CLOSE_RADIUS_PX)
            .expect("path");
        assert!(!is_closed(&finished));
    }

    #[test]
    fn shift_constrain_snaps_straight_rubber_band_in_freehand_and_smooth() {
        let mut s = Stroke::default();
        s.push(Point::new(0.0, 0.0), 0.0);
        // Free mode tracks the exact cursor angle without snapping to 45 degrees.
        s.update_pointer(Point::new(60.0, 17.0), 1.0, StraightMode::Free);
        assert_eq!(s.points.len(), 1, "rubber-band does not leave zig-zags");
        let free_preview = s.preview(None, false, SIMPLIFY_PX, AUTO_CLOSE_RADIUS_PX);
        assert_eq!(free_preview.path.elements().len(), 2);
        let free_end = free_preview.path.elements()[1].end_point().expect("end");
        assert!((free_end.x - 60.0).abs() < 1e-9);
        assert!((free_end.y - 17.0).abs() < 1e-9);

        // Snap45 mode constrains to 0/45/90-degree increments.
        s.update_pointer(Point::new(30.0, 5.0), 1.0, StraightMode::Snap45);
        s.update_pointer(Point::new(40.0, 38.0), 1.0, StraightMode::Snap45);
        s.update_pointer(Point::new(60.0, 4.0), 1.0, StraightMode::Snap45);
        assert_eq!(s.points.len(), 1, "rubber-band does not leave zig-zags");

        let preview = s.preview(None, false, SIMPLIFY_PX, AUTO_CLOSE_RADIUS_PX);
        assert_eq!(preview.close_state, CloseState::Armed);
        assert!(!is_closed(&preview.path));
        assert_eq!(preview.path.elements().len(), 2);
        let preview_end = preview.path.elements()[1].end_point().expect("end");
        let expected_len = (60.0_f64).hypot(4.0);
        assert!((preview_end.x - expected_len).abs() < 1e-9);
        assert!(preview_end.y.abs() < 1e-9);

        for smooth in [false, true] {
            let direct = s
                .finish(smooth, SIMPLIFY_PX, AUTO_CLOSE_RADIUS_PX)
                .expect("direct path");
            assert_eq!(direct.elements().len(), 2, "smooth={smooth}");
            let end = direct.elements()[1].end_point().expect("end");
            assert!((end.x - expected_len).abs() < 1e-9);
            assert!(end.y.abs() < 1e-9);
        }

        s.end_at(Some(Point::new(60.0, 4.0)), StraightMode::Snap45);
        assert_eq!(s.points.len(), 2);
        for smooth in [false, true] {
            let finished = s
                .finish(smooth, SIMPLIFY_PX, AUTO_CLOSE_RADIUS_PX)
                .expect("finished path");
            assert_eq!(finished.elements().len(), 2, "smooth={smooth}");
            let end = finished.elements()[1].end_point().expect("end");
            assert!((end.x - expected_len).abs() < 1e-9);
            assert!(end.y.abs() < 1e-9);
        }
    }

    #[test]
    fn shift_constrain_mixes_with_freehand_and_chains_straight_segments() {
        let mut s = stroke([(0.0, 0.0), (10.0, 2.0), (20.0, 5.0)]);
        s.update_pointer(Point::new(60.0, 17.0), 1.0, StraightMode::Free);
        assert_eq!(s.points.len(), 3);

        // Releasing Shift commits the exact free-angle endpoint and continues freehand.
        s.update_pointer(Point::new(65.0, 25.0), 1.0, StraightMode::Off);
        assert_eq!(s.points.len(), 5);
        assert_eq!(s.points[3], Point::new(60.0, 17.0));
        assert_eq!(s.points[4], Point::new(65.0, 25.0));

        // Second Shift+Ctrl segment anchors at (65, 25) and snaps vertically.
        s.update_pointer(Point::new(67.0, 65.0), 1.0, StraightMode::Snap45);
        s.commit_constrained();
        assert_eq!(s.points.len(), 6);
        let last = s.points[5];
        let expected_v = 25.0 + (2.0_f64).hypot(40.0);
        assert!((last.x - 65.0).abs() < 1e-9);
        assert!((last.y - expected_v).abs() < 1e-9);

        // Chaining hover preview does not mutate committed points; clear discards it.
        s.chaining = true;
        s.update_chained_preview(Some(Point::new(100.0, 80.0)), StraightMode::Free);
        assert_eq!(s.points.len(), 6);
        let hover_preview = s.preview(None, false, SIMPLIFY_PX, AUTO_CLOSE_RADIUS_PX);
        assert_eq!(hover_preview.path.elements().len(), 7);
        s.clear_constrained();
        let after_clear = s.preview(None, false, SIMPLIFY_PX, AUTO_CLOSE_RADIUS_PX);
        assert_eq!(after_clear.path.elements().len(), 6);

        // Undo removes the last committed vertex and clears any preview endpoint.
        s.update_chained_preview(Some(Point::new(100.0, 80.0)), StraightMode::Free);
        assert!(s.undo_last_point());
        assert_eq!(s.points.len(), 5);
        assert_eq!(
            s.preview(None, false, SIMPLIFY_PX, AUTO_CLOSE_RADIUS_PX)
                .path
                .elements()
                .len(),
            5
        );
    }

    #[test]
    fn shift_constrain_closes_polygon_and_preview_matches_finish() {
        // Closed 45-degree snapped square.
        let mut s = Stroke::default();
        s.push(Point::new(0.0, 0.0), 0.0);
        s.update_pointer(Point::new(40.0, 1.0), 1.0, StraightMode::Snap45);
        s.commit_constrained();
        s.update_pointer(Point::new(41.0, 40.0), 1.0, StraightMode::Snap45);
        s.commit_constrained();
        s.update_pointer(Point::new(1.0, 41.0), 1.0, StraightMode::Snap45);
        s.commit_constrained();
        s.update_pointer(Point::new(0.5, 0.2), 1.0, StraightMode::Snap45);

        let preview = s.preview(None, false, SIMPLIFY_PX, AUTO_CLOSE_RADIUS_PX);
        assert_eq!(preview.close_state, CloseState::Ready);
        assert!(is_closed(&preview.path));

        s.end_at(Some(Point::new(0.5, 0.2)), StraightMode::Snap45);
        let finished = s
            .finish(false, SIMPLIFY_PX, AUTO_CLOSE_RADIUS_PX)
            .expect("closed polygon");
        assert!(is_closed(&finished));

        // Closed arbitrary-angle triangle with StraightMode::Free.
        let mut tri = Stroke::default();
        tri.push(Point::new(0.0, 0.0), 0.0);
        tri.end_at(Some(Point::new(40.0, 13.0)), StraightMode::Free);
        tri.end_at(Some(Point::new(12.0, 48.0)), StraightMode::Free);
        tri.update_pointer(Point::new(0.4, 0.3), 1.0, StraightMode::Free);
        let tri_preview = tri.preview(None, false, SIMPLIFY_PX, AUTO_CLOSE_RADIUS_PX);
        assert_eq!(tri_preview.close_state, CloseState::Ready);
        assert!(is_closed(&tri_preview.path));
        tri.end_at(Some(Point::new(0.4, 0.3)), StraightMode::Free);
        assert!(is_closed(
            &tri.finish(false, SIMPLIFY_PX, AUTO_CLOSE_RADIUS_PX)
                .expect("triangle")
        ));

        // A 2-point Shift stroke never reports Ready.
        let mut line = Stroke::default();
        line.push(Point::new(0.0, 0.0), 0.0);
        line.update_pointer(Point::new(30.0, 1.0), 1.0, StraightMode::Snap45);
        let line_preview = line.preview(
            Some(Point::new(0.0, 0.0)),
            false,
            SIMPLIFY_PX,
            AUTO_CLOSE_RADIUS_PX,
        );
        assert_eq!(line_preview.close_state, CloseState::Armed);
        assert!(!is_closed(&line_preview.path));

        // Zero-length Shift press must not leak an unsnapped raw `end` passed to `preview`.
        let mut zero = Stroke::default();
        zero.push(Point::new(0.0, 0.0), 0.0);
        zero.update_pointer(Point::new(0.0, 0.0), 1.0, StraightMode::Free);
        let zero_preview = zero.preview(
            Some(Point::new(50.0, 17.0)),
            false,
            SIMPLIFY_PX,
            AUTO_CLOSE_RADIUS_PX,
        );
        assert_eq!(zero_preview.close_state, CloseState::Inactive);
        assert_eq!(zero_preview.path.elements().len(), 1);
    }

    #[test]
    fn shift_constrain_handles_hostile_points_cap_and_panning_release() {
        let mut s = Stroke::default();
        s.push(Point::new(0.0, 0.0), 0.0);
        s.update_pointer(Point::new(20.0, 2.0), 1.0, StraightMode::Snap45);
        s.update_pointer(Point::new(f64::NAN, 0.0), 1.0, StraightMode::Snap45);
        s.update_pointer(Point::new(f64::INFINITY, 10.0), 1.0, StraightMode::Free);
        // Simulate release while panning: no release position, still commits last valid snap.
        s.end_at(None, StraightMode::Snap45);
        assert_eq!(s.points.len(), 2);
        let expected_len = (20.0_f64).hypot(2.0);
        assert!((s.points[1].x - expected_len).abs() < 1e-9);
        assert!(s.points[1].y.abs() < 1e-9);

        // Capped stroke ignores constrained updates and preview endpoints.
        let mut capped = Stroke::default();
        for i in 0..MAX_SAMPLES {
            capped.push(Point::new(i as f64, 0.0), 0.0);
        }
        capped.update_pointer(
            Point::new(MAX_SAMPLES as f64 + 50.0, 5.0),
            1.0,
            StraightMode::Free,
        );
        capped.end_at(
            Some(Point::new(MAX_SAMPLES as f64 + 50.0, 5.0)),
            StraightMode::Snap45,
        );
        assert_eq!(capped.points.len(), MAX_SAMPLES);
        let preview = capped.preview(
            Some(Point::new(0.0, 0.0)),
            false,
            SIMPLIFY_PX,
            AUTO_CLOSE_RADIUS_PX,
        );
        assert_eq!(preview.close_state, CloseState::Armed);
        assert!(!is_closed(&preview.path));
    }

    #[test]
    fn smooth_freehand_keeps_chained_shift_segments_straight() {
        let mut s = Stroke::default();
        s.push(Point::new(0.0, 0.0), 0.0);
        s.end_at(Some(Point::new(40.0, 0.0)), StraightMode::Free);
        s.end_at(Some(Point::new(40.0, 40.0)), StraightMode::Free);

        let path = s
            .finish(true, SIMPLIFY_PX, AUTO_CLOSE_RADIUS_PX)
            .expect("smooth chained path");
        assert_eq!(
            path.elements(),
            &[
                PathEl::MoveTo(Point::new(0.0, 0.0)),
                PathEl::LineTo(Point::new(40.0, 0.0)),
                PathEl::LineTo(Point::new(40.0, 40.0)),
            ]
        );
    }

    #[test]
    fn smooth_freehand_mixed_and_narrow_closed_shift_polygon() {
        // Freehand curve followed by two straight Shift segments in Smooth Freehand.
        let mut mixed = Stroke::default();
        for i in 0..=20 {
            let x = f64::from(i) * 2.0;
            mixed.push(Point::new(x, (x * 0.15).sin() * 8.0), 0.0);
        }
        mixed.end_at(Some(Point::new(80.0, 0.0)), StraightMode::Free);
        mixed.end_at(Some(Point::new(80.0, 40.0)), StraightMode::Free);
        let path = mixed
            .finish(true, SIMPLIFY_PX, AUTO_CLOSE_RADIUS_PX)
            .expect("mixed path");
        let els = path.elements();
        assert!(
            els.iter().any(|e| matches!(e, PathEl::CurveTo(..))),
            "freehand portion stays curved: {els:?}"
        );
        assert_eq!(
            els.get(els.len().saturating_sub(2)),
            Some(&PathEl::LineTo(Point::new(80.0, 0.0)))
        );
        assert_eq!(els.last(), Some(&PathEl::LineTo(Point::new(80.0, 40.0))));

        // Narrow straight rectangle in Smooth Freehand: preview and finish agree on closure.
        let mut rect = Stroke::default();
        rect.push(Point::new(0.0, 0.0), 0.0);
        rect.end_at(Some(Point::new(4.0, 0.0)), StraightMode::Snap45);
        rect.end_at(Some(Point::new(4.0, 8.0)), StraightMode::Snap45);
        rect.end_at(Some(Point::new(0.0, 8.0)), StraightMode::Snap45);
        rect.update_pointer(Point::new(0.0, 0.0), 0.0, StraightMode::Snap45);
        let preview = rect.preview(None, true, SIMPLIFY_PX, AUTO_CLOSE_RADIUS_PX);
        assert_eq!(preview.close_state, CloseState::Ready);
        assert!(is_closed(&preview.path));
        rect.end_at(Some(Point::new(0.0, 0.0)), StraightMode::Snap45);
        let finished = rect
            .finish(true, SIMPLIFY_PX, AUTO_CLOSE_RADIUS_PX)
            .expect("closed rect");
        assert!(is_closed(&finished));
        assert!(
            finished
                .elements()
                .iter()
                .all(|e| !matches!(e, PathEl::CurveTo(..))),
            "all straight edges stay straight: {finished:?}"
        );
    }

    #[test]
    fn smooth_freehand_closed_mixed_stroke_preserves_smoothing_across_freehand_seam() {
        // Start in the middle of a smooth arc at (0, 20), draw to (40, 0), add two straight
        // Shift edges (40, 0) -> (60, 20) -> (40, 40), then continue smoothly back to (0, 20).
        let mut s = Stroke::default();
        for i in 0..=10 {
            let t = std::f64::consts::PI - (f64::from(i) / 10.0) * (std::f64::consts::PI * 0.5);
            s.push(
                Point::new(40.0 + 40.0 * t.cos(), 20.0 - 20.0 * t.sin()),
                0.0,
            );
        }
        // Force exact boundary at (40, 0) before starting the straight Shift segments.
        s.push(Point::new(40.0, 0.0), 0.0);
        s.end_at(Some(Point::new(60.0, 20.0)), StraightMode::Free);
        s.end_at(Some(Point::new(40.0, 40.0)), StraightMode::Free);
        for i in 1..=10 {
            let t =
                std::f64::consts::PI * 0.5 + (f64::from(i) / 10.0) * (std::f64::consts::PI * 0.5);
            s.push(
                Point::new(40.0 + 40.0 * t.cos(), 20.0 + 20.0 * t.sin()),
                0.0,
            );
        }

        let path = s
            .finish(true, SIMPLIFY_PX, AUTO_CLOSE_RADIUS_PX)
            .expect("closed mixed smooth path");
        assert!(is_closed(&path), "path should close: {path:?}");
        let els = path.elements();
        assert_eq!(els.first(), Some(&PathEl::MoveTo(Point::new(40.0, 40.0))));

        let first_line = els
            .iter()
            .position(|el| matches!(el, PathEl::LineTo(_)))
            .expect("straight edge line_to");
        assert!(first_line > 1, "freehand run should emit curves: {els:?}");
        assert!(
            els[1..first_line]
                .iter()
                .all(|el| matches!(el, PathEl::CurveTo(..))),
            "unconstrained seam must stay curved: {els:?}"
        );
        assert_eq!(els[first_line - 1].end_point(), Some(Point::new(40.0, 0.0)));
        assert_eq!(els[first_line], PathEl::LineTo(Point::new(60.0, 20.0)));
        assert_eq!(els.last(), Some(&PathEl::ClosePath));
    }

    #[test]
    fn smooth_freehand_narrow_closed_mixed_loop_does_not_collapse_to_line() {
        use craft_behavior::kurbo::Shape as _;

        let mut s = Stroke::default();
        s.push(Point::new(0.0, 0.0), 0.0);
        s.end_at(Some(Point::new(100.0, 0.0)), StraightMode::Free);
        s.push(Point::new(100.0, 5.0), 0.0);
        s.push(Point::new(0.0, 5.0), 0.0);
        s.push(Point::new(0.0, 0.0), 0.0);

        let preview = s.preview(None, true, SIMPLIFY_PX, AUTO_CLOSE_RADIUS_PX);
        assert_eq!(preview.close_state, CloseState::Ready);

        let finished = s
            .finish(true, SIMPLIFY_PX, AUTO_CLOSE_RADIUS_PX)
            .expect("closed narrow mixed loop");
        assert!(is_closed(&finished), "expected closed path: {finished:?}");
        assert!(
            finished
                .elements()
                .iter()
                .any(|el| matches!(el, PathEl::CurveTo(..))),
            "expected curved return instead of collapsed line: {finished:?}"
        );
        assert!(
            finished.bounding_box().height() > 0.0,
            "expected non-zero height: {finished:?}"
        );
    }
}
