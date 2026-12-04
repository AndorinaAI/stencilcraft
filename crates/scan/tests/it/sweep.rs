//! Sweep-fill relation tests and the hostile-input sweep.

use std::collections::BTreeSet;

use crate::fixtures;
use crate::fixtures::{
    distance_to_segment, point_in_region_evenodd, rect_path, rotate_path, square_with_hole,
};
use kurbo::{BezPath, Point, Vec2};
use stencilcraft_scan::sweep::{SweepParams, sweep};
use stencilcraft_scan::{Move, ScanError, ScanLine};

fn rect_ring(x0: f64, y0: f64, x1: f64, y1: f64) -> Vec<Point> {
    vec![
        Point::new(x0, y0),
        Point::new(x1, y0),
        Point::new(x1, y1),
        Point::new(x0, y1),
    ]
}

fn polygon_path(points: &[(f64, f64)]) -> BezPath {
    let mut path = BezPath::new();
    let Some(first) = points.first() else {
        return path;
    };
    path.move_to(*first);
    for point in points.iter().skip(1) {
        path.line_to(*point);
    }
    path.close_path();
    path
}

fn mid(a: Point, b: Point) -> Point {
    a.lerp(b, 0.5)
}

fn normal(angle_deg: f64) -> Vec2 {
    let angle = angle_deg.to_radians();
    Vec2::new(-angle.sin(), angle.cos())
}

fn on_length(lines: &[ScanLine]) -> f64 {
    lines
        .iter()
        .flat_map(fixtures::on_segments)
        .map(|(a, b, _)| (b - a).hypot())
        .sum()
}

fn boundary_distance(p: Point, rings: &[Vec<Point>]) -> f64 {
    let mut best = f64::INFINITY;
    for ring in rings {
        let n = ring.len();
        for (i, a) in ring.iter().enumerate() {
            let Some(&b) = ring.get((i + 1) % n) else {
                continue;
            };
            best = best.min(distance_to_segment(p, *a, b));
        }
    }
    best
}

fn max_level() -> u32 {
    500
}

#[test]
fn strokes_stay_inside_region_and_skip_hole() {
    let path = square_with_hole();
    let rings = vec![
        rect_ring(0.0, 0.0, 40.0, 40.0),
        rect_ring(10.0, 10.0, 30.0, 30.0),
    ];
    let params = SweepParams {
        line_interval_mm: 1.0,
        ..SweepParams::default()
    };
    let lines = sweep(&path, &params, max_level()).expect("sweep");

    for (start, end, level) in lines.iter().flat_map(fixtures::on_segments) {
        assert_eq!(level, max_level());
        let center = mid(start, end);
        assert!(
            point_in_region_evenodd(&rings, center),
            "stroke midpoint {center:?} is outside the region"
        );
        assert!(
            !(center.x > 10.0 && center.x < 30.0 && center.y > 10.0 && center.y < 30.0),
            "stroke midpoint {center:?} is inside the hole"
        );
    }
}

#[test]
fn coverage_within_half_interval() {
    let path = square_with_hole();
    let rings = vec![
        rect_ring(0.0, 0.0, 40.0, 40.0),
        rect_ring(10.0, 10.0, 30.0, 30.0),
    ];
    let params = SweepParams {
        line_interval_mm: 1.0,
        ..SweepParams::default()
    };
    let segments: Vec<_> = sweep(&path, &params, max_level())
        .expect("sweep")
        .iter()
        .flat_map(fixtures::on_segments)
        .collect();

    for yi in 0..80 {
        for xi in 0..80 {
            let p = Point::new(xi as f64 * 0.5 + 0.25, yi as f64 * 0.5 + 0.25);
            if !point_in_region_evenodd(&rings, p) || boundary_distance(p, &rings) <= 1.0 {
                continue;
            }
            let nearest = segments
                .iter()
                .map(|(a, b, _)| distance_to_segment(p, *a, *b))
                .fold(f64::INFINITY, f64::min);
            assert!(
                nearest <= 0.5 + 1e-6,
                "point {p:?} is {nearest} from the nearest stroke"
            );
        }
    }
}

#[test]
fn line_count_within_one_of_extent_over_interval() {
    let path = square_with_hole();
    for angle in [0.0, 90.0] {
        let params = SweepParams {
            line_interval_mm: 1.0,
            angle_deg: angle,
            ..SweepParams::default()
        };
        let lines = sweep(&path, &params, max_level()).expect("sweep");
        let n = normal(angle);
        let mut offsets = BTreeSet::new();
        for line in &lines {
            if let Some(Move::Rapid(p)) = line.moves.first() {
                offsets.insert((p.to_vec2().dot(n) * 1e6).round() as i64);
            }
        }
        let expected = 40.0 / 1.0;
        let actual = offsets.len() as f64;
        assert!(
            (actual - expected).abs() <= 1.0,
            "angle {angle}: {actual} lines, expected about {expected}"
        );
    }
}

#[test]
fn bidirectional_alternates_direction() {
    let path = rect_path(0.0, 0.0, 10.0, 10.0);
    let mut params = SweepParams {
        line_interval_mm: 1.0,
        ..SweepParams::default()
    };
    let d = Vec2::new(1.0, 0.0);

    let lines = sweep(&path, &params, max_level()).expect("sweep");
    assert_eq!(lines.len(), 10);
    let signs: Vec<f64> = lines
        .iter()
        .map(|line| {
            let segments = fixtures::on_segments(line);
            assert_eq!(segments.len(), 1);
            let (start, end, _) = segments[0];
            (end - start).dot(d)
        })
        .collect();
    for pair in signs.windows(2) {
        assert!(
            pair[0] * pair[1] < 0.0,
            "consecutive lines must run in opposite directions"
        );
    }

    params.bidirectional = false;
    let lines = sweep(&path, &params, max_level()).expect("sweep");
    for line in &lines {
        let (start, end, _) = fixtures::on_segments(line)[0];
        assert!((end - start).dot(d) > 0.0);
    }
}

#[test]
fn overscan_moves_are_laser_off_and_outside_region() {
    let path = rect_path(0.0, 0.0, 10.0, 10.0);
    let rings = vec![rect_ring(0.0, 0.0, 10.0, 10.0)];
    let params = SweepParams {
        line_interval_mm: 1.0,
        overscan_mm: 2.0,
        ..SweepParams::default()
    };
    let lines = sweep(&path, &params, max_level()).expect("sweep");

    for line in &lines {
        match line.moves.as_slice() {
            [
                Move::Rapid(run_up),
                Move::Feed {
                    to: start,
                    level: 0,
                },
                Move::Feed {
                    to: end,
                    level: laser,
                },
                Move::Feed {
                    to: run_out,
                    level: 0,
                },
            ] => {
                assert_eq!(*laser, max_level());
                assert!(!point_in_region_evenodd(&rings, *run_up));
                assert!(!point_in_region_evenodd(&rings, *run_out));
                assert!(!point_in_region_evenodd(&rings, mid(*run_up, *start)));
                assert!(!point_in_region_evenodd(&rings, mid(*end, *run_out)));
            }
            other => panic!("unexpected overscan move list: {other:?}"),
        }
    }
}

#[test]
fn thin_region_gets_one_middle_line() {
    let params = SweepParams {
        line_interval_mm: 1.0,
        ..SweepParams::default()
    };

    let lines = sweep(&rect_path(0.0, 0.0, 10.0, 0.8), &params, max_level()).expect("sweep");
    assert_eq!(lines.len(), 1);
    let (start, end, _) = fixtures::on_segments(&lines[0])[0];
    assert!((start.y - 0.4).abs() < 1e-9);
    assert!(((end.x - start.x).abs() - 10.0).abs() < 1e-9);

    let lines = sweep(&rect_path(0.0, 0.0, 10.0, 0.05), &params, max_level()).expect("sweep");
    assert_eq!(lines.len(), 1);
    let (start, _, _) = fixtures::on_segments(&lines[0])[0];
    assert!((start.y - 0.025).abs() < 1e-9);

    let lines = sweep(&rect_path(0.0, 0.0, 10.0, 1.0), &params, max_level()).expect("sweep");
    assert_eq!(lines.len(), 1);
    let (start, _, _) = fixtures::on_segments(&lines[0])[0];
    assert!((start.y - 0.5).abs() < 1e-9);

    let lines = sweep(&rect_path(0.0, 0.0, 10.0, 0.0), &params, max_level()).expect("sweep");
    assert!(lines.is_empty());
}

#[test]
fn degenerate_ring_gives_no_burn_dot() {
    let mut diagonal = BezPath::new();
    diagonal.move_to((0.0, 0.0));
    diagonal.line_to((10.0, 10.0));
    diagonal.line_to((0.0, 0.0));
    diagonal.close_path();

    let mut identical = BezPath::new();
    identical.move_to((2.0, 2.0));
    identical.line_to((2.0, 2.0));
    identical.line_to((2.0, 2.0));
    identical.close_path();

    for angle in [0.0, 30.0] {
        let params = SweepParams {
            line_interval_mm: 1.0,
            angle_deg: angle,
            ..SweepParams::default()
        };
        for path in [&diagonal, &identical] {
            let lines = sweep(path, &params, max_level()).expect("sweep");
            for (start, end, _) in lines.iter().flat_map(fixtures::on_segments) {
                assert!((end - start).hypot() >= 1e-9);
            }
        }
    }
    let params = SweepParams::default();
    let lines = sweep(&diagonal, &params, max_level()).expect("sweep");
    assert_eq!(on_length(&lines), 0.0);
}

#[test]
fn cross_hatch_follows_first_family() {
    let path = rect_path(0.0, 0.0, 10.0, 10.0);
    let params = SweepParams {
        line_interval_mm: 2.0,
        cross_hatch: true,
        bidirectional: false,
        ..SweepParams::default()
    };
    let lines = sweep(&path, &params, max_level()).expect("sweep");
    assert_eq!(lines.len(), 10);

    let mut saw_second = false;
    for line in &lines {
        let (start, end, _) = fixtures::on_segments(line)[0];
        let direction = end - start;
        let horizontal = direction.dot(Vec2::new(1.0, 0.0)).abs() / direction.hypot();
        if horizontal < 1e-9 {
            saw_second = true;
        } else {
            assert!(!saw_second, "first family must come before the second");
        }
    }
    assert!(saw_second);

    let first = fixtures::on_segments(&lines[0])[0];
    let second = fixtures::on_segments(&lines[5])[0];
    let first_dir = first.1 - first.0;
    let second_dir = second.1 - second.0;
    let dot = first_dir.dot(second_dir) / (first_dir.hypot() * second_dir.hypot());
    assert!(dot.abs() < 1e-9);
}

#[test]
fn rotation_keeps_total_stroke_length() {
    let base = rect_path(0.0, 0.0, 40.0, 20.0);
    let rotated = rotate_path(&base, 30.0, Point::new(20.0, 10.0));
    let params0 = SweepParams {
        line_interval_mm: 1.0,
        ..SweepParams::default()
    };
    let params30 = SweepParams {
        line_interval_mm: 1.0,
        angle_deg: 30.0,
        ..SweepParams::default()
    };
    let a = on_length(&sweep(&base, &params0, max_level()).expect("sweep"));
    let b = on_length(&sweep(&rotated, &params30, max_level()).expect("sweep"));
    assert!((a - b).abs() / a < 0.02, "unrotated {a}, rotated {b}");
}

#[test]
fn same_input_same_output() {
    let path = square_with_hole();
    let params = SweepParams {
        line_interval_mm: 1.0,
        cross_hatch: true,
        ..SweepParams::default()
    };
    let a = sweep(&path, &params, max_level()).expect("sweep");
    let b = sweep(&path, &params, max_level()).expect("sweep");
    assert_eq!(a, b);
}

#[test]
fn vertex_on_line_is_not_doubled_or_lost() {
    let diamond = polygon_path(&[(-5.0, 0.0), (0.0, 5.0), (5.0, 0.0), (0.0, -5.0)]);
    let params = SweepParams {
        line_interval_mm: 2.0,
        bidirectional: false,
        ..SweepParams::default()
    };
    let expected = [2.0, 6.0, 10.0, 6.0, 2.0];
    for angle in [0.0, 90.0] {
        let params = SweepParams {
            angle_deg: angle,
            ..params.clone()
        };
        let lines = sweep(&diamond, &params, max_level()).expect("sweep");
        assert_eq!(lines.len(), 5);
        for (line, expected) in lines.iter().zip(expected) {
            let segments = fixtures::on_segments(line);
            assert_eq!(segments.len(), 1);
            let (start, end, _) = segments[0];
            assert!(((end - start).hypot() - expected).abs() < 1e-6);
        }
    }
}

#[test]
fn top_edge_on_a_scan_offset_is_excluded() {
    let path = rect_path(0.0, 0.0, 10.0, 7.0);
    let params = SweepParams {
        line_interval_mm: 2.0,
        bidirectional: false,
        ..SweepParams::default()
    };
    let lines = sweep(&path, &params, max_level()).expect("sweep");
    assert_eq!(lines.len(), 3);
    for line in &lines {
        let segments = fixtures::on_segments(line);
        assert_eq!(segments.len(), 1);
        let (start, end, _) = segments[0];
        assert!(((end - start).hypot() - 10.0).abs() < 1e-6);
    }
}

#[test]
fn hostile_params_are_errors() {
    let path = rect_path(0.0, 0.0, 10.0, 10.0);

    for value in [f64::NAN, f64::INFINITY, -1.0, 0.0, 0.0099, 10.01] {
        let params = SweepParams {
            line_interval_mm: value,
            ..SweepParams::default()
        };
        assert!(matches!(
            sweep(&path, &params, max_level()),
            Err(ScanError::Param(_))
        ));
    }
    for value in [f64::NAN, 361.0, -361.0] {
        let params = SweepParams {
            angle_deg: value,
            ..SweepParams::default()
        };
        assert!(matches!(
            sweep(&path, &params, max_level()),
            Err(ScanError::Param(_))
        ));
    }
    for value in [f64::NAN, -1.0, 50.01] {
        let params = SweepParams {
            overscan_mm: value,
            ..SweepParams::default()
        };
        assert!(matches!(
            sweep(&path, &params, max_level()),
            Err(ScanError::Param(_))
        ));
    }
    for value in [f64::NAN, 0.0, 0.0009, 1.01] {
        let params = SweepParams {
            flatten_tolerance_mm: value,
            ..SweepParams::default()
        };
        assert!(matches!(
            sweep(&path, &params, max_level()),
            Err(ScanError::Param(_))
        ));
    }
    for level in [0, stencilcraft_scan::MAX_LEVEL + 1] {
        let params = SweepParams::default();
        assert!(matches!(
            sweep(&path, &params, level),
            Err(ScanError::Param(_))
        ));
    }
}

#[test]
fn hostile_geometry_is_calm() {
    let params = SweepParams::default();

    let mut nan_path = BezPath::new();
    nan_path.move_to((f64::NAN, 0.0));
    nan_path.line_to((1.0, 1.0));
    nan_path.close_path();
    assert!(sweep(&nan_path, &params, max_level()).is_err());

    let mut inf_path = BezPath::new();
    inf_path.move_to((0.0, 0.0));
    inf_path.line_to((f64::INFINITY, 1.0));
    inf_path.close_path();
    assert!(sweep(&inf_path, &params, max_level()).is_err());

    let empty = BezPath::new();
    assert!(
        sweep(&empty, &params, max_level())
            .expect("empty path")
            .is_empty()
    );

    let mut open = BezPath::new();
    open.move_to((0.0, 0.0));
    open.line_to((10.0, 0.0));
    assert!(
        sweep(&open, &params, max_level())
            .expect("open path")
            .is_empty()
    );
}

#[test]
fn oversized_curve_is_rejected_before_flattening() {
    let params = SweepParams {
        flatten_tolerance_mm: 0.001,
        ..SweepParams::default()
    };
    let mut huge = BezPath::new();
    huge.move_to((0.0, 0.0));
    huge.curve_to((1e15, 0.0), (0.0, 1e15), (10.0, 10.0));
    huge.close_path();
    assert!(matches!(
        sweep(&huge, &params, max_level()),
        Err(ScanError::TooLarge(_))
    ));
}

#[test]
fn grid_cap_rejects_before_allocating() {
    let params = SweepParams {
        line_interval_mm: 0.01,
        ..SweepParams::default()
    };
    let tall = rect_path(0.0, 0.0, 1.0, 1000.0);
    assert!(matches!(
        sweep(&tall, &params, max_level()),
        Err(ScanError::TooLarge(_))
    ));

    let mut huge = BezPath::new();
    huge.move_to((0.0, 0.0));
    for i in 0..600_000 {
        huge.line_to((i as f64, 0.0));
    }
    huge.close_path();
    assert!(matches!(
        sweep(&huge, &params, max_level()),
        Err(ScanError::TooLarge(_))
    ));

    let params = SweepParams {
        line_interval_mm: 1.0,
        ..SweepParams::default()
    };
    let mut many_edges = BezPath::new();
    many_edges.move_to((0.0, 0.0));
    for i in 0..5000 {
        let y = if i % 2 == 0 { 0.0 } else { 10000.0 };
        many_edges.line_to((i as f64, y));
    }
    many_edges.close_path();
    assert!(matches!(
        sweep(&many_edges, &params, max_level()),
        Err(ScanError::TooLarge(_))
    ));

    let params = SweepParams {
        line_interval_mm: 1.0,
        cross_hatch: true,
        ..SweepParams::default()
    };
    let wide = rect_path(0.0, 0.0, 12000.0, 12000.0);
    assert!(matches!(
        sweep(&wide, &params, max_level()),
        Err(ScanError::TooLarge(_))
    ));
}
