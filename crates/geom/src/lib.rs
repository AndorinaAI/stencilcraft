//! Geometry primitives for StencilCraft: kurbo re-exports, millimetre helpers,
//! path flattening.
//!
//! The bottom layer of the workspace (L1 in `docs/architecture.md`): nothing here
//! depends on the document model, kerf, exports or the engine. All coordinates are
//! millimetres; coordinate-axis orientation is defined at each format boundary.

pub use kurbo::{
    Affine, BezPath, Circle, CubicBez, Ellipse, Line, ParamCurve, Point, QuadBez, Rect, Shape, Vec2,
};

pub mod regions;
pub use regions::{
    DEFAULT_MERGE_TOL_MM, ExtractedRegion, MAX_EXTRACTED_REGIONS, MAX_REGION_INTERSECTIONS,
    MAX_REGION_SEGMENTS, RegionOptions, extract_enclosed_regions, region_at_point,
};

#[derive(Debug, thiserror::Error)]
#[error("geometry: {0}")]
pub struct GeomError(String);

pub type Result<T> = std::result::Result<T, GeomError>;

/// The smallest length that can meaningfully exist on an artboard; below this a
/// value is treated as zero. Values above this but non-finite are always an error.
pub const MM_EPSILON: f64 = 1e-9;

/// Millimetres per inch: the one inch/mm conversion factor (inch-based mats and page sizes).
pub const MM_PER_INCH: f64 = 25.4;

/// Converts inches at an input boundary to document millimetres.
pub const fn inches_to_mm(inches: f64) -> f64 {
    inches * MM_PER_INCH
}

/// Converts document millimetres to inches at a display boundary.
pub const fn mm_to_inches(mm: f64) -> f64 {
    mm / MM_PER_INCH
}

/// Map an artboard's downward-growing Y coordinate to a Cartesian Y coordinate.
///
/// The board's top is `height_mm` and its bottom is zero in the resulting space.
/// Values outside the board remain outside; non-finite inputs or results are rejected.
pub fn artboard_y_to_cartesian(y_mm: f64, height_mm: f64) -> Result<f64> {
    check_finite_mm(y_mm, "artboard y")?;
    check_finite_mm(height_mm, "artboard height")?;
    check_finite_mm(height_mm - y_mm, "cartesian y")
}

/// Rejects a non-finite millimetre length before it can poison a document.
pub fn check_finite_mm(value: f64, what: &'static str) -> Result<f64> {
    if !value.is_finite() {
        return Err(GeomError(format!("{what}: not a finite length")));
    }
    let _ = MM_EPSILON;
    Ok(value)
}

/// A flattened subpath: the raw points of a contour, plus whether the source path
/// closed it. Used by kerf (offsetting) and every polyline-based exporter.
#[derive(Debug, Clone, PartialEq)]
pub struct Polyline {
    pub points: Vec<Point>,
    pub closed: bool,
}

impl Polyline {
    pub fn from_path(path: &BezPath) -> Vec<Polyline> {
        path_to_polylines(path, DEFAULT_FLATTEN_STEPS)
    }
}

/// Flattening resolution: samples per Bézier segment. 32 steps at artboard scale
/// keeps chord error far below a typical kerf width.
pub const DEFAULT_FLATTEN_STEPS: usize = 32;

/// Convert a path into polylines by sampling Bézier segments (`steps` samples per
/// segment, the last of them the segment's end point). Closed subpaths produce
/// `closed: true` polylines that do not repeat the start point.
pub fn path_to_polylines(path: &BezPath, steps: usize) -> Vec<Polyline> {
    let steps = steps.max(2);
    let mut out: Vec<Polyline> = Vec::new();
    let mut current: Option<Polyline> = None;
    let mut start = Point::ZERO;
    let mut cursor = Point::ZERO;

    for elem in path.elements() {
        match *elem {
            kurbo::PathEl::MoveTo(p) => {
                if let Some(done) = current.take() {
                    out.push(done);
                }
                start = p;
                cursor = p;
                current = Some(Polyline {
                    points: vec![p],
                    closed: false,
                });
            }
            kurbo::PathEl::LineTo(p) => {
                if let Some(pl) = current.as_mut() {
                    pl.points.push(p);
                }
                cursor = p;
            }
            kurbo::PathEl::ClosePath => {
                if let Some(pl) = current.as_mut() {
                    pl.closed = true;
                    // The closing segment is implied: an end point that came back
                    // to the start is not kept a second time.
                    if pl.points.len() > 2
                        && pl
                            .points
                            .last()
                            .is_some_and(|last| last.distance(start) <= MM_EPSILON)
                    {
                        pl.points.pop();
                    }
                }
                cursor = start;
            }
            kurbo::PathEl::QuadTo(c, p) => {
                if let Some(pl) = current.as_mut() {
                    let quad = QuadBez::new(cursor, c, p);
                    for i in 1..steps {
                        let t = i as f64 / steps as f64;
                        pl.points.push(quad.eval(t));
                    }
                    pl.points.push(p);
                }
                cursor = p;
            }
            kurbo::PathEl::CurveTo(c1, c2, p) => {
                if let Some(pl) = current.as_mut() {
                    let cubic = CubicBez::new(cursor, c1, c2, p);
                    for i in 1..steps {
                        let t = i as f64 / steps as f64;
                        pl.points.push(cubic.eval(t));
                    }
                    pl.points.push(p);
                }
                cursor = p;
            }
        }
    }
    if let Some(done) = current.take() {
        out.push(done);
    }
    out
}

/// Signed area of a closed polyline (shoelace): positive when wound
/// counter-clockwise with y up. An open polyline contributes 0.
pub fn signed_area(points: &[Point]) -> f64 {
    if points.len() < 3 {
        return 0.0;
    }
    let mut sum = 0.0;
    for i in 0..points.len() {
        let a = points[i];
        let b = points[(i + 1) % points.len()];
        sum += a.x * b.y - b.x * a.y;
    }
    sum / 2.0
}

/// Bounds of a set of points, or `None` when empty.
pub fn bounds_of_points(points: &[Point]) -> Option<Rect> {
    let mut it = points.iter();
    let first = *it.next()?;
    let mut acc = Rect::from_points(first, first);
    for p in it {
        acc = acc.union(Rect::from_points(*p, *p));
    }
    Some(acc)
}

/// Axis-aligned bounds of every point of every polyline.
pub fn bounds_of_polylines(lines: &[Polyline]) -> Option<Rect> {
    let mut acc: Option<Rect> = None;
    for pl in lines {
        if let Some(r) = bounds_of_points(&pl.points) {
            acc = Some(match acc {
                Some(prev) => prev.union(r),
                None => r,
            });
        }
    }
    acc
}

/// Exact (non-flattened) control-point bounds of a path through kurbo.
pub fn bounds_of_shape(path: &BezPath) -> Option<Rect> {
    path.bounding_box().as_rect()
}

/// Display units. The document is always millimetres; convert only where a value meets
/// the user (fields, rulers, callouts), through these helpers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Unit {
    #[default]
    Mm,
    Cm,
    In,
    Pt,
}

impl Unit {
    pub const ALL: [Unit; 4] = [Unit::Mm, Unit::Cm, Unit::In, Unit::Pt];

    /// Millimetres in one of this unit.
    pub fn mm_per_unit(self) -> f64 {
        match self {
            Unit::Mm => 1.0,
            Unit::Cm => 10.0,
            Unit::In => 25.4,
            Unit::Pt => 25.4 / 72.0,
        }
    }

    pub fn to_mm(self, value: f64) -> f64 {
        value * self.mm_per_unit()
    }

    pub fn from_mm(self, mm: f64) -> f64 {
        mm / self.mm_per_unit()
    }

    pub fn suffix(self) -> &'static str {
        match self {
            Unit::Mm => "mm",
            Unit::Cm => "cm",
            Unit::In => "in",
            Unit::Pt => "pt",
        }
    }

    /// `mm` shown in this unit with `decimals` places and the suffix, e.g. `1.000 in`.
    pub fn format(self, mm: f64, decimals: usize) -> String {
        format!("{:.*} {}", decimals.min(9), self.from_mm(mm), self.suffix())
    }

    /// Parses `12.5`, `12.5mm`, `1 in`, `3cm`, `72 pt` or `2"` into millimetres; a bare
    /// number is in this unit. `None` for anything else or a non-finite result.
    pub fn parse_to_mm(self, text: &str) -> Option<f64> {
        let text = text.trim();
        let (number, unit) = Unit::ALL
            .iter()
            .find_map(|u| text.strip_suffix(u.suffix()).map(|n| (n, *u)))
            .or_else(|| text.strip_suffix('"').map(|n| (n, Unit::In)))
            .unwrap_or((text, self));
        let value: f64 = number.trim().parse().ok()?;
        let mm = unit.to_mm(value);
        mm.is_finite().then_some(mm)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn units_convert_format_and_parse() {
        assert_eq!(Unit::In.to_mm(1.0), 25.4);
        assert!((Unit::Pt.from_mm(25.4) - 72.0).abs() < 1e-12);
        assert_eq!(Unit::Cm.from_mm(15.0), 1.5);
        assert_eq!(Unit::In.format(25.4, 3), "1.000 in");
        assert_eq!(Unit::Mm.parse_to_mm("12.5"), Some(12.5));
        assert_eq!(Unit::In.parse_to_mm("2"), Some(50.8));
        assert_eq!(Unit::Mm.parse_to_mm(" 1 in "), Some(25.4));
        assert_eq!(Unit::Mm.parse_to_mm("2\""), Some(50.8));
        assert_eq!(Unit::Mm.parse_to_mm("3cm"), Some(30.0));
        assert_eq!(Unit::Mm.parse_to_mm("abc"), None);
        assert_eq!(Unit::Mm.parse_to_mm("1e400"), None);
        for unit in Unit::ALL {
            assert!((unit.to_mm(unit.from_mm(123.4)) - 123.4).abs() < 1e-9);
        }
    }

    fn square(side: f64) -> BezPath {
        let mut p = BezPath::new();
        p.move_to(Point::ZERO);
        p.line_to(Point::new(side, 0.0));
        p.line_to(Point::new(side, side));
        p.line_to(Point::new(0.0, side));
        p.close_path();
        p
    }

    #[test]
    fn flatten_square_closes() {
        let lines = path_to_polylines(&square(10.0), 4);
        assert_eq!(lines.len(), 1);
        let pl = &lines[0];
        assert!(pl.closed);
        assert_eq!(pl.points.len(), 4);
        assert_eq!(pl.points[0], Point::ZERO);
        assert_eq!(pl.points[2], Point::new(10.0, 10.0));
    }

    #[test]
    fn area_sign_of_square() {
        let lines = path_to_polylines(&square(10.0), 4);
        let area = signed_area(&lines[0].points);
        assert!((area - 100.0).abs() < 1e-9, "got {area}");
    }

    #[test]
    fn cubic_flattens_to_steps_per_segment() {
        let end = Point::new(0.0, 20.0);
        let mut p = BezPath::new();
        p.move_to(Point::ZERO);
        p.curve_to(Point::new(10.0, 0.0), Point::new(20.0, 10.0), end);
        p.close_path();
        let steps = 8;
        let lines = path_to_polylines(&p, steps);
        assert_eq!(lines.len(), 1);
        // The move plus `steps` samples of the segment, the last of them its end
        // point. The curve ends away from the start, so the close drops nothing.
        assert_eq!(lines[0].points.len(), 1 + steps);
        assert_eq!(lines[0].points.last(), Some(&end));
    }

    #[test]
    fn an_open_curve_ends_on_its_end_point() {
        let quad_end = Point::new(100.0, 0.0);
        let cubic_end = Point::new(100.0, 50.0);
        let after = Point::new(0.0, 50.0);
        let mut p = BezPath::new();
        p.move_to(Point::ZERO);
        p.quad_to(Point::new(50.0, 30.0), quad_end);
        p.curve_to(Point::new(130.0, 10.0), Point::new(130.0, 40.0), cubic_end);
        p.line_to(after);
        p.move_to(Point::new(0.0, 80.0));
        p.quad_to(Point::new(50.0, 110.0), Point::new(100.0, 80.0));
        let lines = path_to_polylines(&p, 4);
        assert_eq!(lines.len(), 2);
        let first = &lines[0].points;
        assert!(!lines[0].closed);
        assert!(first.contains(&quad_end), "the quad reaches its end point");
        // The line after the cubic starts from the cubic's end point, not from its
        // last interior sample.
        assert_eq!(first.last(), Some(&after));
        assert_eq!(first.iter().rev().nth(1), Some(&cubic_end));
        assert_eq!(lines[1].points.last(), Some(&Point::new(100.0, 80.0)));
    }

    #[test]
    fn a_closed_curve_back_to_the_start_does_not_repeat_it() {
        let start = Point::new(10.0, 0.0);
        let mut lens = BezPath::new();
        lens.move_to(start);
        lens.quad_to(Point::new(0.0, 10.0), Point::new(-10.0, 0.0));
        lens.curve_to(Point::new(-5.0, -10.0), Point::new(5.0, -10.0), start);
        lens.close_path();
        let circle = kurbo::Circle::new(Point::new(3.0, 4.0), 25.0).to_path(0.01);
        // Relative path data adds its steps up, so the end meets the start only
        // within rounding: 0.1 + 0.2 is not 0.3.
        let mut summed = BezPath::new();
        summed.move_to(Point::new(0.3, 0.0));
        summed.quad_to(Point::new(5.0, 10.0), Point::new(10.0, 0.0));
        summed.quad_to(Point::new(5.0, -10.0), Point::new(0.1 + 0.2, 0.0));
        summed.close_path();
        for path in [lens, circle, summed] {
            let lines = path_to_polylines(&path, 8);
            assert_eq!(lines.len(), 1);
            let pl = &lines[0];
            assert!(pl.closed);
            let first = pl.points[0];
            let last = pl.points[pl.points.len() - 1];
            let shortest_edge = pl
                .points
                .windows(2)
                .map(|w| w[0].distance(w[1]))
                .fold(f64::INFINITY, f64::min);
            // The closing edge is an edge like the others, not a zero-length one.
            assert!(
                first.distance(last) >= shortest_edge * 0.5,
                "the last point repeats the start: {first:?} {last:?}"
            );
        }
    }

    #[test]
    fn bounds_union_works() {
        let lines = path_to_polylines(&square(10.0), 4);
        let b = bounds_of_polylines(&lines).unwrap();
        assert_eq!(b, Rect::new(0.0, 0.0, 10.0, 10.0));
    }
}
