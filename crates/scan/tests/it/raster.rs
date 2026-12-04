//! Raster relation tests and the hostile-image raster sweep.

use crate::fixtures::on_segments;
use kurbo::Vec2;
use stencilcraft_scan::raster::{DitherMethod, ImageView, RasterMode, RasterParams, raster};
use stencilcraft_scan::{Move, ScanError, ScanLine};

fn image(width: u32, height: u32, value: impl Fn(u32, u32) -> u8) -> Vec<u8> {
    let mut rgba = Vec::with_capacity((width as usize) * (height as usize) * 4);
    for y in 0..height {
        for x in 0..width {
            let grey = value(x, y);
            rgba.extend_from_slice(&[grey, grey, grey, 255]);
        }
    }
    rgba
}

fn uniform(width: u32, height: u32, grey: u8) -> Vec<u8> {
    image(width, height, |_, _| grey)
}

fn checkerboard(width: u32, height: u32, cell: u32) -> Vec<u8> {
    image(width, height, |x, y| {
        if (x / cell + y / cell).is_multiple_of(2) {
            0
        } else {
            255
        }
    })
}

fn view<'a>(
    rgba: &'a [u8],
    width_px: u32,
    height_px: u32,
    x_mm: f64,
    y_mm: f64,
    width_mm: f64,
    height_mm: f64,
) -> ImageView<'a> {
    ImageView {
        width_px,
        height_px,
        rgba,
        x_mm,
        y_mm,
        width_mm,
        height_mm,
    }
}

fn energy(lines: &[ScanLine]) -> f64 {
    lines
        .iter()
        .flat_map(on_segments)
        .map(|(start, end, level)| f64::from(level) * (end - start).hypot())
        .sum()
}

fn max_level() -> u32 {
    1000
}

#[test]
fn checkerboard_runs_equal_cell_size() {
    let rgba = checkerboard(80, 80, 8);
    let picture = view(&rgba, 80, 80, 5.0, 5.0, 40.0, 40.0);
    let params = RasterParams {
        line_interval_mm: 0.5,
        mode: RasterMode::Threshold,
        threshold: 128,
        bidirectional: false,
        overscan_mm: 0.0,
        ..RasterParams::default()
    };
    let lines = raster(&picture, &params, max_level()).expect("raster");

    for (start, end, _) in lines.iter().flat_map(on_segments) {
        let length = (end - start).hypot();
        assert!(
            (length - 4.0).abs() <= 0.5 + 1e-6,
            "run length {length} is not one checker cell"
        );
        for point in [start, end] {
            assert!(point.x >= 5.0 - 1e-6 && point.x <= 45.0 + 1e-6);
            assert!(point.y >= 5.0 - 1e-6 && point.y <= 45.0 + 1e-6);
        }
    }
}

#[test]
fn all_white_emits_no_laser_on_move() {
    let rgba = uniform(32, 32, 255);
    let picture = view(&rgba, 32, 32, 0.0, 0.0, 16.0, 16.0);
    for (mode, dither) in [
        (RasterMode::Threshold, DitherMethod::Bayer),
        (RasterMode::Dither, DitherMethod::Bayer),
        (RasterMode::Dither, DitherMethod::ErrorDiffusion),
        (RasterMode::Grayscale, DitherMethod::Bayer),
    ] {
        let params = RasterParams {
            line_interval_mm: 0.5,
            mode,
            dither,
            overscan_mm: 0.0,
            ..RasterParams::default()
        };
        let lines = raster(&picture, &params, max_level()).expect("raster");
        assert!(lines.iter().flat_map(on_segments).next().is_none());
    }
}

#[test]
fn all_black_threshold_burns_every_line_full_width() {
    let rgba = uniform(32, 32, 0);
    let picture = view(&rgba, 32, 32, 0.0, 0.0, 16.0, 16.0);
    let params = RasterParams {
        line_interval_mm: 0.5,
        mode: RasterMode::Threshold,
        threshold: 128,
        bidirectional: false,
        overscan_mm: 0.0,
        ..RasterParams::default()
    };
    let lines = raster(&picture, &params, max_level()).expect("raster");
    let expected = 16.0 / 0.5;
    assert!((lines.len() as f64 - expected).abs() <= 1.0);
    for line in &lines {
        let segments = on_segments(line);
        assert_eq!(segments.len(), 1);
        let (start, end, _) = segments[0];
        assert!(((end - start).hypot() - 16.0).abs() <= 0.5 + 1e-6);
    }
}

#[test]
fn grayscale_energy_grows_with_darkness() {
    let width = 32.0;
    let height = 32.0;
    let params = RasterParams {
        line_interval_mm: 0.5,
        mode: RasterMode::Grayscale,
        min_power_pct: 0.0,
        max_power_pct: 100.0,
        overscan_mm: 0.0,
        ..RasterParams::default()
    };
    let mut previous = 0.0;
    let mut black = 0.0;
    for grey in [255u8, 192, 128, 64, 0] {
        let rgba = uniform(64, 64, grey);
        let picture = view(&rgba, 64, 64, 0.0, 0.0, width, height);
        let current = energy(&raster(&picture, &params, max_level()).expect("raster"));
        assert!(current >= previous);
        if grey == 0 {
            black = current;
        }
        previous = current;
        if grey != 255 && black > 0.0 {
            let expected = 1.0 - f64::from(grey) / 255.0;
            assert!(
                (current / black - expected).abs() < 0.03,
                "grey {grey}: ratio {} expected {expected}",
                current / black
            );
        }
    }
}

#[test]
fn grayscale_levels_are_quantised_to_max_level() {
    let rgba = uniform(16, 16, 255);
    let picture = view(&rgba, 16, 16, 0.0, 0.0, 8.0, 8.0);
    let params = RasterParams {
        line_interval_mm: 0.5,
        mode: RasterMode::Grayscale,
        min_power_pct: 20.0,
        max_power_pct: 100.0,
        overscan_mm: 0.0,
        ..RasterParams::default()
    };
    let lines = raster(&picture, &params, max_level()).expect("raster");
    let levels: Vec<u32> = lines
        .iter()
        .flat_map(on_segments)
        .map(|(_, _, level)| level)
        .collect();
    assert!(!levels.is_empty());
    for level in levels {
        assert!(level <= max_level());
        assert!(
            (f64::from(level) - 0.2 * f64::from(max_level())).abs()
                <= 0.01 * f64::from(max_level())
        );
    }
}

#[test]
fn invert_swaps_dark_and_light() {
    let params = RasterParams {
        line_interval_mm: 0.5,
        mode: RasterMode::Grayscale,
        overscan_mm: 0.0,
        ..RasterParams::default()
    };
    let dark = uniform(32, 32, 64);
    let light = uniform(32, 32, 191);
    let dark_picture = view(&dark, 32, 32, 0.0, 0.0, 16.0, 16.0);
    let light_picture = view(&light, 32, 32, 0.0, 0.0, 16.0, 16.0);
    let inverted = RasterParams {
        invert: true,
        ..params.clone()
    };
    let a = energy(&raster(&dark_picture, &inverted, max_level()).expect("raster"));
    let b = energy(&raster(&light_picture, &params, max_level()).expect("raster"));
    assert!((a - b).abs() / b < 0.05);
}

#[test]
fn dither_energy_tracks_darkness() {
    let width = 16.0;
    let height = 16.0;
    for method in [DitherMethod::Bayer, DitherMethod::ErrorDiffusion] {
        let params = RasterParams {
            line_interval_mm: 0.5,
            mode: RasterMode::Dither,
            dither: method,
            overscan_mm: 0.0,
            ..RasterParams::default()
        };
        let mut previous = 0.0;
        let mut mid_ratio = 0.0;
        for grey in [255u8, 192, 128, 64, 0] {
            let rgba = uniform(32, 32, grey);
            let picture = view(&rgba, 32, 32, 0.0, 0.0, width, height);
            let lines = raster(&picture, &params, max_level()).expect("raster");
            let current = energy(&lines);
            assert!(current >= previous);
            for (_, _, level) in lines.iter().flat_map(on_segments) {
                assert!(level == 0 || level == max_level());
            }
            if grey == 128 {
                let rows = (height / params.line_interval_mm).round();
                mid_ratio = current / (f64::from(max_level()) * rows * width);
            }
            previous = current;
        }
        assert!(
            (0.4..=0.6).contains(&mid_ratio),
            "{method:?} mid-grey ratio {mid_ratio}"
        );
    }
}

#[test]
fn dither_is_deterministic() {
    let rgba = checkerboard(32, 32, 4);
    let picture = view(&rgba, 32, 32, 2.0, 3.0, 16.0, 16.0);
    for method in [DitherMethod::Bayer, DitherMethod::ErrorDiffusion] {
        let params = RasterParams {
            line_interval_mm: 0.5,
            mode: RasterMode::Dither,
            dither: method,
            ..RasterParams::default()
        };
        let a = raster(&picture, &params, max_level()).expect("raster");
        let b = raster(&picture, &params, max_level()).expect("raster");
        assert_eq!(a, b);
    }
}

#[test]
fn bidirectional_alternates_line_order() {
    let rgba = checkerboard(32, 32, 4);
    let picture = view(&rgba, 32, 32, 0.0, 0.0, 16.0, 16.0);
    let params = RasterParams {
        line_interval_mm: 0.5,
        mode: RasterMode::Threshold,
        threshold: 128,
        bidirectional: true,
        overscan_mm: 0.0,
        ..RasterParams::default()
    };
    let lines = raster(&picture, &params, max_level()).expect("raster");
    let signs: Vec<f64> = lines
        .iter()
        .map(|line| {
            let (start, end, _) = on_segments(line)[0];
            (end - start).dot(Vec2::new(1.0, 0.0))
        })
        .collect();
    for pair in signs.windows(2) {
        assert!(pair[0] * pair[1] < 0.0);
    }

    let params = RasterParams {
        bidirectional: false,
        ..params
    };
    let lines = raster(&picture, &params, max_level()).expect("raster");
    for line in &lines {
        let (start, end, _) = on_segments(line)[0];
        assert!((end - start).dot(Vec2::new(1.0, 0.0)) > 0.0);
    }
}

#[test]
fn overscan_is_laser_off_and_outside_the_run() {
    let rgba = uniform(16, 16, 0);
    let picture = view(&rgba, 16, 16, 5.0, 5.0, 8.0, 8.0);
    let params = RasterParams {
        line_interval_mm: 0.5,
        mode: RasterMode::Threshold,
        threshold: 128,
        bidirectional: false,
        overscan_mm: 2.0,
        ..RasterParams::default()
    };
    let lines = raster(&picture, &params, max_level()).expect("raster");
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
                assert!(run_up.x < 5.0);
                assert!(run_out.x > 13.0);
                assert!((start.y - end.y).abs() < 1e-9);
                assert!((start.y - run_up.y).abs() < 1e-9);
                assert!((end.y - run_out.y).abs() < 1e-9);
            }
            other => panic!("unexpected overscan moves: {other:?}"),
        }
    }
}

#[test]
fn scan_angle_90_scans_columns() {
    let rgba = uniform(16, 32, 0);
    let picture = view(&rgba, 16, 32, 0.0, 0.0, 8.0, 16.0);
    let params = RasterParams {
        line_interval_mm: 0.5,
        mode: RasterMode::Threshold,
        threshold: 128,
        bidirectional: false,
        overscan_mm: 0.0,
        scan_angle_deg: 90.0,
        ..RasterParams::default()
    };
    let lines = raster(&picture, &params, max_level()).expect("raster");
    let expected = 8.0 / 0.5;
    assert!((lines.len() as f64 - expected).abs() <= 1.0);
    for line in &lines {
        let segments = on_segments(line);
        assert_eq!(segments.len(), 1);
        let (start, end, _) = segments[0];
        assert!((start.x - end.x).abs() < 1e-9);
        assert!(((end - start).hypot() - 16.0).abs() <= 0.5 + 1e-6);
    }
}

#[test]
fn hostile_params_are_errors() {
    let rgba = uniform(2, 2, 0);
    let picture = view(&rgba, 2, 2, 0.0, 0.0, 1.0, 1.0);

    for value in [f64::NAN, f64::INFINITY, 0.0, -1.0, 0.0199, 5.01] {
        let params = RasterParams {
            line_interval_mm: value,
            ..RasterParams::default()
        };
        assert!(matches!(
            raster(&picture, &params, max_level()),
            Err(ScanError::Param(_))
        ));
    }
    for (min, max) in [(f64::NAN, 100.0), (-1.0, 100.0), (0.0, 100.1), (80.0, 20.0)] {
        let params = RasterParams {
            min_power_pct: min,
            max_power_pct: max,
            ..RasterParams::default()
        };
        assert!(matches!(
            raster(&picture, &params, max_level()),
            Err(ScanError::Param(_))
        ));
    }
    for angle in [f64::NAN, 45.0, 180.0] {
        let params = RasterParams {
            scan_angle_deg: angle,
            ..RasterParams::default()
        };
        assert!(matches!(
            raster(&picture, &params, max_level()),
            Err(ScanError::Param(_))
        ));
    }
    for value in [f64::NAN, -1.0, 50.01] {
        let params = RasterParams {
            overscan_mm: value,
            ..RasterParams::default()
        };
        assert!(matches!(
            raster(&picture, &params, max_level()),
            Err(ScanError::Param(_))
        ));
    }
    for level in [0, stencilcraft_scan::MAX_LEVEL + 1] {
        let params = RasterParams::default();
        assert!(matches!(
            raster(&picture, &params, level),
            Err(ScanError::Param(_))
        ));
    }
}

#[test]
fn hostile_images_are_errors() {
    let params = RasterParams::default();
    let valid = uniform(2, 2, 0);

    let cases = [
        view(&valid[..15], 2, 2, 0.0, 0.0, 1.0, 1.0),
        view(&valid, 0, 2, 0.0, 0.0, 1.0, 1.0),
        view(&valid, 2, 0, 0.0, 0.0, 1.0, 1.0),
        view(&valid, 2, 2, 0.0, 0.0, 0.0, 1.0),
        view(&valid, 2, 2, 0.0, 0.0, 1.0, f64::INFINITY),
        view(&valid, 2, 2, f64::NAN, 0.0, 1.0, 1.0),
        view(&valid, 2, 2, 0.0, f64::INFINITY, 1.0, 1.0),
        view(&valid, 1, 1, 0.0, 0.0, 1e-12, 1.0),
    ];
    for picture in cases {
        assert!(matches!(
            raster(&picture, &params, max_level()),
            Err(ScanError::BadImage(_))
        ));
    }

    // A source image larger than the pixel cap is refused before allocation.
    assert!(matches!(
        raster(
            &view(&[], u32::MAX, u32::MAX, 0.0, 0.0, 1.0, 1.0),
            &params,
            max_level()
        ),
        Err(ScanError::TooLarge(_))
    ));

    for (x, y) in [(0.0, 0.0), (-5.0, -7.0)] {
        let picture = view(&valid, 2, 2, x, y, 1.0, 1.0);
        assert!(raster(&picture, &params, max_level()).is_ok());
    }
}

#[test]
fn run_cap_rejects_a_pixel_checkerboard() {
    let params = RasterParams {
        line_interval_mm: 0.5,
        mode: RasterMode::Threshold,
        threshold: 128,
        bidirectional: false,
        overscan_mm: 0.0,
        ..RasterParams::default()
    };

    let huge = checkerboard(2400, 1000, 1);
    let picture = view(&huge, 2400, 1000, 0.0, 0.0, 1200.0, 500.0);
    assert!(matches!(
        raster(&picture, &params, max_level()),
        Err(ScanError::TooLarge(_))
    ));

    let smaller = checkerboard(600, 1000, 1);
    let picture = view(&smaller, 600, 1000, 0.0, 0.0, 300.0, 500.0);
    assert!(raster(&picture, &params, max_level()).is_ok());
}

#[test]
fn grid_cap_rejects_before_allocating() {
    let rgba = uniform(2, 2, 0);
    let params = RasterParams {
        line_interval_mm: 0.02,
        ..RasterParams::default()
    };

    let too_many_cells = view(&rgba, 2, 2, 0.0, 0.0, 100.0, 100.0);
    assert!(matches!(
        raster(&too_many_cells, &params, max_level()),
        Err(ScanError::TooLarge(_))
    ));

    let too_many_lines = view(&rgba, 2, 2, 0.0, 0.0, 500.0, 1.0);
    assert!(matches!(
        raster(&too_many_lines, &params, max_level()),
        Err(ScanError::TooLarge(_))
    ));

    let huge_placement = view(&rgba, 2, 2, 0.0, 0.0, 10_000.0, 10_000.0);
    assert!(matches!(
        raster(&huge_placement, &params, max_level()),
        Err(ScanError::TooLarge(_))
    ));
}
