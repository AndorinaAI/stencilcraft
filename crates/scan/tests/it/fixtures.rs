//! Generated geometry and relation helpers shared by plans 06-03 and 06-04.

#![allow(dead_code)] // used by the sweep and raster plans that follow this scaffold

use kurbo::{Affine, BezPath, Circle, Point, Shape};
use stencilcraft_scan::{Move, ScanLine};

/// A closed axis-aligned rectangle.
pub fn rect_path(x0: f64, y0: f64, x1: f64, y1: f64) -> BezPath {
    let mut path = BezPath::new();
    path.move_to((x0, y0));
    path.line_to((x1, y0));
    path.line_to((x1, y1));
    path.line_to((x0, y1));
    path.close_path();
    path
}

/// A closed circle approximated to a fine tolerance.
pub fn circle_path(cx: f64, cy: f64, r: f64) -> BezPath {
    Circle::new((cx, cy), r).to_path(0.001)
}

/// A 40x40 square with a 10x10 hole, both closed in one even-odd path.
pub fn square_with_hole() -> BezPath {
    let mut path = rect_path(0.0, 0.0, 40.0, 40.0);
    for element in rect_path(10.0, 10.0, 30.0, 30.0).elements() {
        path.push(*element);
    }
    path
}

/// Rotate a path by `deg` degrees counter-clockwise about `about`.
pub fn rotate_path(path: &BezPath, deg: f64, about: Point) -> BezPath {
    let mut rotated = path.clone();
    rotated.apply_affine(Affine::rotate_about(deg.to_radians(), about));
    rotated
}

/// Each laser-on feed as `(start, end, level)`.
pub fn on_segments(line: &ScanLine) -> Vec<(Point, Point, u32)> {
    let mut out = Vec::new();
    let mut current = None;
    for movement in &line.moves {
        match movement {
            Move::Rapid(to) => current = Some(*to),
            Move::Feed { to, level } => {
                if let (Some(start), true) = (current, *level > 0) {
                    out.push((start, *to, *level));
                }
                current = Some(*to);
            }
        }
    }
    out
}

/// Even-odd point-in-region test over closed rings.
pub fn point_in_region_evenodd(rings: &[Vec<Point>], p: Point) -> bool {
    let mut inside = false;
    for ring in rings {
        let n = ring.len();
        if n < 2 {
            continue;
        }
        for i in 0..n {
            let a = ring[i];
            let b = ring[(i + 1) % n];
            if (a.y > p.y) != (b.y > p.y) {
                let x = a.x + (p.y - a.y) * (b.x - a.x) / (b.y - a.y);
                if p.x < x {
                    inside = !inside;
                }
            }
        }
    }
    inside
}

/// Shortest distance from `p` to segment `a`-`b`.
pub fn distance_to_segment(p: Point, a: Point, b: Point) -> f64 {
    let ab = b - a;
    let length_squared = ab.length_squared();
    let t = if length_squared == 0.0 {
        0.0
    } else {
        ((p - a).dot(ab) / length_squared).clamp(0.0, 1.0)
    };
    (a + ab * t).distance(p)
}
