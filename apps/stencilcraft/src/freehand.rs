//! Freehand and Smooth Freehand drawing, following Silhouette Studio: the stroke follows the
//! pointer until release and closes when it ends on its start. Freehand keeps the stroke's
//! shape (dropping points that add nothing); Smooth Freehand simplifies it further and passes a
//! smooth curve through what is left, so it has no sharp angles.

use stencilcraft_geom::{BezPath, Point};

use crate::click_draw::{curve_through, polyline};

/// The most samples one stroke keeps, so a long scribble stays bounded.
pub const MAX_SAMPLES: usize = 20_000;

/// Simplification tolerance in screen pixels for freehand strokes.
pub const SIMPLIFY_PX: f64 = 0.75;

/// Auto-close radius in screen pixels when closing a freehand stroke on its start.
pub const AUTO_CLOSE_RADIUS_PX: f64 = 16.0;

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

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Stroke {
    pub points: Vec<Point>,
}

impl Stroke {
    /// Add a pointer sample, skipping ones closer than `min_step` (mm) to the last.
    pub fn push(&mut self, at: Point, min_step: f64) {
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

    /// The farthest Euclidean distance (mm) reached from the first sample.
    pub fn max_distance_from_start(&self) -> f64 {
        let Some(first) = self.points.first() else {
            return 0.0;
        };
        self.points
            .iter()
            .map(|p| (*p - *first).hypot())
            .fold(0.0_f64, f64::max)
    }

    /// Auto-close state given an optional live pointer position `end`.
    /// When the stroke has already reached [`MAX_SAMPLES`], `end` is ignored because new samples
    /// will be dropped by [`Self::push`].
    pub fn close_state(&self, end: Option<Point>, close_radius: f64) -> CloseState {
        let max_dist = self.max_distance_from_start();
        self.close_state_with_max(end, close_radius, max_dist)
    }

    fn close_state_with_max(
        &self,
        end: Option<Point>,
        close_radius: f64,
        max_dist: f64,
    ) -> CloseState {
        let close_radius = sanitize_non_negative(close_radius);
        if close_radius <= 0.0 {
            return CloseState::Inactive;
        }
        let Some(first) = self.points.first() else {
            return CloseState::Inactive;
        };
        if max_dist <= close_radius * 0.25 {
            return CloseState::Inactive;
        }
        if self.points.len() < 4 {
            return CloseState::Armed;
        }
        let end = if self.points.len() >= MAX_SAMPLES {
            self.points.last().copied()
        } else {
            end.filter(|p| p.x.is_finite() && p.y.is_finite())
                .or_else(|| self.points.last().copied())
        };
        if let Some(end) = end
            && (end - *first).hypot() <= close_radius.min(max_dist * 0.5)
        {
            CloseState::Ready
        } else {
            CloseState::Armed
        }
    }

    /// Whether the stroke has moved meaningfully away from its start point relative to `close_radius`.
    #[cfg(test)]
    pub fn has_left_start(&self, close_radius: f64) -> bool {
        !matches!(self.close_state(None, close_radius), CloseState::Inactive)
    }

    /// Whether ending the stroke at `end` (or its last sample when `None`) should close the path.
    #[cfg(test)]
    pub fn can_close_at(&self, end: Option<Point>, close_radius: f64) -> bool {
        self.close_state(end, close_radius) == CloseState::Ready
    }

    /// Whether the stroke's current end is in range to close on its start.
    #[cfg(test)]
    pub fn can_close(&self, close_radius: f64) -> bool {
        self.can_close_at(None, close_radius)
    }

    /// The finished path: `tolerance` (mm) is how far the result may stray from the samples;
    /// the stroke closes when its end is within `close_radius` (mm) of its start after leaving it.
    /// `None` when the stroke is too short to be a line.
    pub fn finish(&self, smooth: bool, tolerance: f64, close_radius: f64) -> Option<BezPath> {
        let first = self.points.first()?;
        let base_tolerance = sanitize_non_negative(tolerance);
        let close_radius = sanitize_non_negative(close_radius);
        let max_dist = self.max_distance_from_start();
        let closed = self.close_state_with_max(None, close_radius, max_dist) == CloseState::Ready;
        let mut points = self.points.clone();
        if closed {
            // Only trim tiny trailing hooks right on top of the start so a larger close radius
            // does not chew off the final closing arc.
            let hook_radius = close_radius
                .min(max_dist * 0.25)
                .min((base_tolerance * 4.0).max(close_radius * 0.25));
            while points.len() > 3
                && points
                    .last()
                    .is_some_and(|p| (*p - *first).hypot() <= hook_radius)
            {
                points.pop();
            }
        }
        let tolerance = if smooth {
            base_tolerance * 8.0
        } else {
            base_tolerance
        };
        let mut kept = simplify(&points, tolerance);
        // Simplifying always keeps the first sample; on a closed loop that start is just a
        // seam, so drop it when the loop passes close enough without it.
        if closed
            && kept.len() > 4
            && let (Some(start), Some(before), Some(after)) =
                (kept.first(), kept.last(), kept.get(1))
            && distance_to_segment(*start, *before, *after) <= tolerance
        {
            kept.remove(0);
        }
        if kept.len() < 2 {
            return None;
        }
        Some(if smooth {
            curve_through(&kept, closed && kept.len() >= 3)
        } else {
            polyline(&kept, closed && kept.len() >= 3)
        })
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

    #[test]
    fn close_state_transitions_and_respects_sample_cap() {
        let mut s = Stroke::default();
        assert_eq!(s.close_state(None, 16.0), CloseState::Inactive);
        s.push(Point::new(0.0, 0.0), 0.0);
        s.push(Point::new(2.0, 0.0), 0.0);
        assert_eq!(s.close_state(None, 16.0), CloseState::Inactive);
        s.push(Point::new(20.0, 0.0), 0.0);
        assert_eq!(s.close_state(None, 16.0), CloseState::Armed);
        s.push(Point::new(20.0, 20.0), 0.0);
        assert_eq!(s.close_state(None, 16.0), CloseState::Armed);
        assert_eq!(
            s.close_state(Some(Point::new(1.0, 1.0)), 16.0),
            CloseState::Ready
        );
        assert_eq!(
            s.close_state(Some(Point::new(1.0, 1.0)), 0.0),
            CloseState::Inactive
        );

        let mut capped = Stroke::default();
        for i in 0..MAX_SAMPLES {
            capped.push(Point::new(i as f64, 0.0), 0.0);
        }
        assert_eq!(capped.points.len(), MAX_SAMPLES);
        assert_eq!(
            capped.close_state(Some(Point::new(0.0, 0.0)), 16.0),
            CloseState::Armed,
            "at MAX_SAMPLES a live end near start must not preview Ready when tail is far"
        );
    }
}
