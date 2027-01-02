//! The preview parser pins the dialect the writer emits (OUT-01, OUT-02, OUT-06).

use stencilcraft_gcode::preview::{PreviewError, PreviewStatus, parse, parse_with_warnings};

#[test]
fn parses_the_default_golden_into_two_operations() -> Result<(), Box<dyn std::error::Error>> {
    let preview = parse(super::GOLDEN_DEFAULT)?;
    assert_eq!(preview.operations.len(), 2);

    let cut = &preview.operations[0];
    assert_eq!(cut.name, "cut");
    assert_eq!(cut.kind, "cut");
    assert_eq!(cut.status, PreviewStatus::Emitted);
    assert_eq!(cut.power, Some(500));
    assert_eq!(cut.feed, Some(1000.0));
    assert_eq!(cut.passes, Some(1));
    assert_eq!(cut.paths.len(), 1);
    assert_eq!(
        (cut.paths[0].points[0].x, cut.paths[0].points[0].y),
        (0.0, 0.0)
    );
    assert_eq!(
        (cut.paths[0].points[1].x, cut.paths[0].points[1].y),
        (10.0, 0.0)
    );
    assert!(!cut.paths[0].closed);

    let engrave = &preview.operations[1];
    assert_eq!(engrave.name, "engrave");
    assert_eq!(engrave.kind, "engrave");
    assert_eq!(engrave.status, PreviewStatus::Emitted);
    assert_eq!(engrave.power, Some(500));
    assert_eq!(engrave.feed, Some(1000.0));
    assert_eq!(engrave.paths.len(), 1);
    Ok(())
}

#[test]
fn empty_operations_take_their_warning_reason() -> Result<(), Box<dyn std::error::Error>> {
    let text = "\
; operation fill (engrave)
M5
; operation cut (cut)
G0 X0 Y0
M4 S500
G1 X10 Y0 F1000
M5
";
    let warnings = vec![
        "operation fill: Fill skipped 1 path(s) with no closed region".to_string(),
        "operation cut (cut) skipped: no G-code driver for tool Pen".to_string(),
    ];
    let preview = parse_with_warnings(text, &warnings)?;
    assert_eq!(preview.operations.len(), 2, "one entry per operation");
    assert_eq!(
        preview.operations[0].status,
        PreviewStatus::Empty("Fill skipped 1 path(s) with no closed region".to_string()),
        "an operation that ran but wrote nothing names its reason"
    );
    assert!(
        matches!(preview.operations[1].status, PreviewStatus::Emitted),
        "a writer warning never relabels an operation that emitted: {:?}",
        preview.operations[1].status
    );
    let summary = preview.summary();
    assert!(
        summary[0].contains("fill (engrave) empty: Fill skipped"),
        "{summary:?}"
    );
    Ok(())
}

#[test]
fn collapses_the_skip_pair_and_marks_hidden() -> Result<(), Box<dyn std::error::Error>> {
    let text = "\
; operation score (score)
; operation score (score) skipped: no G-code driver for tool Creaser
; operation hidden (cut)
; (operation hidden, skipped)
";
    let preview = parse(text)?;
    assert_eq!(preview.operations.len(), 2);

    let score = &preview.operations[0];
    assert_eq!(
        score.status,
        PreviewStatus::Skipped("no G-code driver for tool Creaser".to_string())
    );
    assert!(score.paths.is_empty());
    assert_eq!(score.power, None);
    assert_eq!(score.feed, None);
    assert_eq!(score.passes, None);

    let hidden = &preview.operations[1];
    assert_eq!(hidden.status, PreviewStatus::Skipped("hidden".to_string()));
    assert!(hidden.paths.is_empty());
    Ok(())
}

#[test]
fn reads_passes_and_marks_closed_paths() -> Result<(), Box<dyn std::error::Error>> {
    let text = "\
; operation cut (cut)
; 400 power, 3 passes
G0 X0 Y0
M3 S133 ; pass 1 of 3
G1 X10 Y0
G1 X10 Y10
G1 X0 Y10
G1 X0 Y0
M5
";
    let preview = parse(text)?;
    let op = &preview.operations[0];
    assert_eq!(op.passes, Some(3));
    assert_eq!(op.paths.len(), 1);
    assert!(op.paths[0].closed);
    assert_eq!(op.paths[0].points.len(), 5);
    Ok(())
}

#[test]
fn a_contour_retraced_in_the_same_place_is_one_path() -> Result<(), Box<dyn std::error::Error>> {
    let pass = |n: u32| {
        format!("G0 X0 Y0\nM3 S133 ; pass {n} of 3\nG1 X10 Y0\nG1 X10 Y10\nG1 X0 Y0\nM5\n")
    };
    let text = format!(
        "; operation cut (cut)\n; 400 power, 3 passes\n{}{}{}G0 X20 Y20\nM3 S133 ; pass 1 of 3\nG1 X30 Y20\nM5\n",
        pass(1),
        pass(2),
        pass(3)
    );
    let preview = parse(&text)?;
    let op = &preview.operations[0];
    assert_eq!(op.passes, Some(3));
    assert_eq!(
        op.paths.len(),
        2,
        "two contours, however many passes each has"
    );
    Ok(())
}

#[test]
fn contours_in_different_places_stay_separate_paths() -> Result<(), Box<dyn std::error::Error>> {
    let text = "\
; operation cut (cut)
G0 X0 Y0
M3 S100
G1 X10 Y0
M5
G0 X0 Y1
M3 S100
G1 X10 Y1
M5
G0 X0 Y0
M3 S100
G1 X10 Y0
M5
";
    let preview = parse(text)?;
    assert_eq!(
        preview.operations[0].paths.len(),
        2,
        "two places, and a retrace of the first adds nothing"
    );
    Ok(())
}

#[test]
fn feed_moves_with_zero_power_are_not_cut_paths() -> Result<(), Box<dyn std::error::Error>> {
    let text = "\
; operation engrave (engrave)
G0 X0 Y0
M4 S500
G1 X1 Y0 S0 F1000
G1 X2 Y0 S500 F1000
G1 X3 Y0 S0 F1000
M5
";
    let preview = parse(text)?;
    let op = &preview.operations[0];
    assert_eq!(op.paths.len(), 1, "S0 overscan runs are not cuts");
    assert_eq!(op.paths[0].points.len(), 2);
    assert_eq!(
        (op.paths[0].points[0].x, op.paths[0].points[0].y),
        (1.0, 0.0)
    );
    assert_eq!(
        (op.paths[0].points[1].x, op.paths[0].points[1].y),
        (2.0, 0.0)
    );
    Ok(())
}

#[test]
fn rejects_arcs_modes_and_bad_numbers() {
    assert!(matches!(
        parse("; operation cut (cut)\nG2 X0 Y0\n"),
        Err(PreviewError::UnsupportedArc { line: 2 })
    ));
    assert!(matches!(
        parse("; operation cut (cut)\nG20\n"),
        Err(PreviewError::UnsupportedMode { line: 2, .. })
    ));
    assert!(matches!(
        parse("; operation cut (cut)\nG91\n"),
        Err(PreviewError::UnsupportedMode { line: 2, .. })
    ));
    // A supported word after an unsupported one does not launder the line.
    assert!(matches!(
        parse("; operation cut (cut)\nG91 G1 X10 Y0\n"),
        Err(PreviewError::UnsupportedMode { line: 2, .. })
    ));
    assert!(matches!(
        parse("; operation cut (cut)\nG2 G17 X0 Y0\n"),
        Err(PreviewError::UnsupportedArc { line: 2 })
    ));
    assert!(matches!(
        parse("; operation cut (cut)\nG1 XNaN Y0\n"),
        Err(PreviewError::BadNumber { line: 2, .. })
    ));
    assert!(matches!(
        parse("G1 X1 Y1\n"),
        Err(PreviewError::MissingOperation { line: 1 })
    ));
}

#[test]
fn a_later_g_word_cannot_hide_an_unsupported_one() {
    assert!(matches!(
        parse("; operation cut (cut)\nG91 G1 X10 Y0\n"),
        Err(PreviewError::UnsupportedMode { line: 2, .. })
    ));
    assert!(matches!(
        parse("; operation cut (cut)\nG2 G17 X10 Y0\n"),
        Err(PreviewError::UnsupportedArc { line: 2 })
    ));
}

#[test]
fn operation_names_are_not_read_as_skip_suffixes() -> Result<(), Box<dyn std::error::Error>> {
    let text = "\
; operation part (old) skipped: draft (cut)
; 500 power, 1 passes
G0 X0 Y0
G1 X10 Y0
; operation score (score)
; operation score (score) skipped: no tool assigned
";
    let preview = parse(text)?;
    assert_eq!(preview.operations.len(), 2);
    let first = &preview.operations[0];
    assert_eq!(first.name, "part (old) skipped: draft");
    assert_eq!(first.kind, "cut");
    assert_eq!(first.status, PreviewStatus::Emitted);
    assert_eq!(first.paths.len(), 1);
    assert_eq!(
        preview.operations[1].status,
        PreviewStatus::Skipped("no tool assigned".to_string())
    );
    Ok(())
}

#[test]
fn ignores_unknown_commands() -> Result<(), Box<dyn std::error::Error>> {
    let preview = parse("; operation cut (cut)\nG4 P0\nM8\nG0 X1 Y1\nG1 X2 Y2\n")?;
    assert_eq!(preview.operations.len(), 1);
    assert_eq!(preview.operations[0].paths.len(), 1);
    Ok(())
}

#[test]
fn summary_names_status_and_settings() -> Result<(), Box<dyn std::error::Error>> {
    let text = "\
; operation cut (cut)
G0 X0 Y0
M4 S500
G1 X10 Y0 F1000
M5
; operation score (score)
; operation score (score) skipped: no G-code driver for tool Creaser
";
    let preview = parse(text)?;
    let summary = preview.summary();
    assert_eq!(summary.len(), 2);
    assert!(summary[0].starts_with("preview: "));
    assert!(summary[0].contains("cut (cut) emitted"));
    assert!(summary[0].contains("power 500"));
    assert!(summary[0].contains("feed 1000"));
    assert!(summary[0].contains("passes 1"));
    assert!(summary[0].contains("paths 1"));
    assert!(summary[1].contains("score (score) skipped: no G-code driver for tool Creaser"));
    assert!(summary[1].contains("paths 0"));
    Ok(())
}

#[test]
fn parser_preserves_control_characters_for_the_cli_to_sanitize()
-> Result<(), Box<dyn std::error::Error>> {
    let preview = parse("; operation bad\u{1b}name (cut)\nG0 X0 Y0\nG1 X1 Y1\n")?;
    assert!(preview.summary()[0].contains('\u{1b}'));
    Ok(())
}

#[test]
fn an_operation_name_that_looks_like_a_header_keeps_its_name() {
    let preview = parse("; operation part (old) skipped: draft (cut)\nG1 X10 Y0 S100\n").unwrap();
    assert_eq!(preview.operations.len(), 1);
    let op = &preview.operations[0];
    assert_eq!(op.name, "part (old) skipped: draft");
    assert_eq!(op.kind, "cut");
    assert_eq!(op.status, PreviewStatus::Emitted);
    assert_eq!(op.paths.len(), 1, "the emitted path is kept");
}

#[test]
fn a_skipped_header_still_names_its_operation_and_reason() {
    let preview = parse("; operation photo (engrave) skipped: raster has no image\n").unwrap();
    let op = &preview.operations[0];
    assert_eq!(op.name, "photo");
    assert_eq!(op.kind, "engrave");
    assert_eq!(
        op.status,
        PreviewStatus::Skipped("raster has no image".to_string())
    );
    assert!(preview.moves.is_empty());
}

#[test]
fn timeline_keeps_travel_and_cut_order_with_inline_feed_and_power() {
    use stencilcraft_gcode::preview::{DEFAULT_RAPID_MM_PER_MIN, MoveKind};

    let text = "\
; operation cut (cut)
G0 X10 Y0
M3 S450
G1 X30 Y0 F600
G1 X30 Y10
M5
";
    let preview = parse(text).unwrap();
    assert_eq!(preview.moves.len(), 3);
    assert_eq!(preview.moves[0].kind, MoveKind::Travel);
    assert_eq!(
        (preview.moves[0].from.x, preview.moves[0].to.x),
        (0.0, 10.0)
    );
    assert_eq!(preview.moves[0].feed_mm_per_min, None);

    assert_eq!(preview.moves[1].kind, MoveKind::Cut);
    assert_eq!(preview.moves[1].feed_mm_per_min, Some(600.0));
    assert_eq!(preview.moves[1].power, Some(450));

    assert_eq!(preview.moves[2].kind, MoveKind::Cut);
    assert_eq!(preview.moves[2].feed_mm_per_min, Some(600.0));
    assert_eq!(preview.moves[2].power, Some(450));

    let stats = preview.stats(None, DEFAULT_RAPID_MM_PER_MIN);
    assert!((stats.travel_length_mm - 10.0).abs() < 1e-9);
    assert!((stats.cut_length_mm - 30.0).abs() < 1e-9);
    // Travel: 10 / 3000 * 60 = 0.2 s; Cut: 30 / 600 * 60 = 3.0 s.
    assert!((stats.travel_time_s - 0.2).abs() < 1e-9);
    assert!((stats.cut_time_s - 3.0).abs() < 1e-9);
    assert!((stats.total_time_s - 3.2).abs() < 1e-9);
    let extents = stats.cut_extents.unwrap();
    assert!((extents.min_x - 10.0).abs() < 1e-9);
    assert!((extents.max_x - 30.0).abs() < 1e-9);
    assert!((extents.max_y - 10.0).abs() < 1e-9);
    assert!(!extents.exceeds_bounds(30.0, 10.0));
    assert!(extents.exceeds_bounds(25.0, 10.0));
}

#[test]
fn overscan_feed_moves_use_their_own_feed_as_travel() {
    use stencilcraft_gcode::preview::MoveKind;

    let text = "\
; operation engrave (engrave)
G0 X0 Y0
M4 S500
G1 X10 Y0 S0 F1200
G1 X20 Y0 S500 F1200
G1 X30 Y0 S0 F1200
M5
";
    let preview = parse(text).unwrap();
    assert_eq!(preview.moves.len(), 3);
    assert_eq!(preview.moves[0].kind, MoveKind::Travel);
    assert_eq!(preview.moves[0].feed_mm_per_min, Some(1200.0));
    assert_eq!(preview.moves[0].power, Some(0));
    assert_eq!(preview.moves[1].kind, MoveKind::Cut);
    assert_eq!(preview.moves[2].kind, MoveKind::Travel);
    // 20 mm travel at 1200 mm/min = 1.0 s (not 3000 mm/min rapid).
    let stats = preview.stats(None, 3000.0);
    assert!((stats.travel_time_s - 1.0).abs() < 1e-9);
    assert!((stats.cut_time_s - 0.5).abs() < 1e-9);
}

#[test]
fn multipass_tags_leading_rapid_with_its_pass_and_filters_cleanly() {
    use stencilcraft_gcode::preview::MoveKind;

    let pass = |n: u32, x0: f64| {
        format!(
            "G0 X{x0} Y0\nM3 S133 ; pass {n} of 3\nG1 X{} Y0 F1000\nM5\n",
            x0 + 10.0
        )
    };
    let text = format!(
        "; operation cut (cut)\n; 400 power, 3 passes\n{}{}{}{}",
        pass(1, 0.0),
        pass(2, 0.0),
        pass(3, 0.0),
        pass(1, 20.0),
    );
    let preview = parse(&text).unwrap();
    // Pass 1 of contour 2 has a leading rapid from (10,0) -> (20,0) tagged pass 1 (not 3).
    let contour2_rapid = preview
        .moves
        .iter()
        .find(|m| {
            m.kind == MoveKind::Travel
                && (m.from.x - 10.0).abs() < 1e-9
                && (m.to.x - 20.0).abs() < 1e-9
        })
        .unwrap();
    assert_eq!(contour2_rapid.pass, 1);

    let pass2 = preview.timeline(Some(2), 3000.0);
    assert!(!pass2.is_empty());
    assert!(pass2.indices().iter().all(|&i| preview.moves[i].pass == 2));
}

#[test]
fn hidden_and_paired_skipped_operations_emit_no_moves() {
    let text = "\
; operation hidden_op (cut)
G0 X5 Y5
M3 S200
G1 X15 Y5 F1000
M5
; (operation hidden, skipped)
; operation skip_op (cut)
; operation skip_op (cut) skipped: no driver
; operation live_op (cut)
G0 X0 Y0
M3 S300
G1 X10 Y0 F1000
M5
";
    let preview = parse(text).unwrap();
    assert!(preview.moves.iter().all(|m| m.operation == Some(2)));
}

#[test]
fn footer_return_travel_is_not_attributed_to_skipped_or_hidden_operation() {
    use stencilcraft_gcode::preview::MoveKind;

    let commented = "\
; operation live_op (cut)
G0 X10 Y0
M3 S400
G1 X30 Y10 F1000
M5
; operation hidden_op (cut)
; operation hidden_op (operation hidden, skipped)
M5 ; tool off
G0 X0 Y0 ; return to origin
";
    let preview = parse(commented).unwrap();
    let stats = preview.stats(None, 3000.0);
    assert_eq!(stats.operations[1].move_count, 0);
    assert_eq!(stats.operations[1].travel_length_mm, 0.0);
    let return_mv = preview.moves.last().unwrap();
    assert_eq!(return_mv.kind, MoveKind::Travel);
    assert_eq!(return_mv.operation, None);
    assert_eq!(return_mv.pass, 0);
    assert!((return_mv.length_mm() - (30.0_f64.hypot(10.0))).abs() < 1e-6);
    assert!(stats.travel_length_mm >= 10.0 + 30.0_f64.hypot(10.0) - 1e-6);

    let bare = "\
; operation live_op (cut)
G0 X10 Y0
M3 S400
G1 X30 Y10 F1000
M5
; operation skipped_op (cut) skipped: no driver
G0 X0 Y0
";
    let preview_bare = parse(bare).unwrap();
    let stats_bare = preview_bare.stats(None, 3000.0);
    assert_eq!(stats_bare.operations[1].move_count, 0);
    assert_eq!(preview_bare.moves.last().unwrap().operation, None);
}

#[test]
fn multipass_fill_export_tags_both_passes_for_filtering_and_stats() {
    use stencilcraft_doc::{Document, Operation, OperationKind, Strategy, SweepSettings};
    use stencilcraft_gcode::GcodeSettings;

    let mut doc = Document::default();
    let mut rect = kurbo::BezPath::new();
    rect.move_to((0.0, 0.0));
    rect.line_to((20.0, 0.0));
    rect.line_to((20.0, 5.0));
    rect.line_to((0.0, 5.0));
    rect.close_path();
    let id = doc.push_shape(0, rect).unwrap().id;
    doc.operations.push(Operation {
        id: 1,
        name: "fill_2pass".to_string(),
        kind: OperationKind::Engrave,
        settings: stencilcraft_doc::OperationSettings {
            strategy: Some(Strategy::Fill),
            passes: 2,
            power: 40.0,
            speed_mm_per_min: 600.0,
            fill: Some(SweepSettings {
                line_interval_mm: 2.0,
                ..SweepSettings::default()
            }),
            ..Default::default()
        },
        color: None,
        visible: true,
        locked: false,
        members: vec![id],
        icon: None,
    });
    let report = stencilcraft_gcode::export_report(
        &doc,
        &GcodeSettings {
            ramp_power: true,
            ..GcodeSettings::default()
        },
    )
    .unwrap();
    let preview =
        stencilcraft_gcode::preview::parse_with_warnings(&report.text, &report.warnings).unwrap();
    let full = preview.stats(None, 3000.0);
    assert_eq!(full.max_pass, 2, "expected 2 passes in:\n{}", report.text);

    let pass1 = preview.stats(Some(1), 3000.0);
    let pass2 = preview.stats(Some(2), 3000.0);
    assert!(pass1.cut_length_mm > 0.0);
    assert!((pass1.cut_length_mm - pass2.cut_length_mm).abs() < 1e-6);

    let tl1 = preview.timeline(Some(1), 3000.0);
    let tl2 = preview.timeline(Some(2), 3000.0);
    assert!(!tl1.is_empty());
    assert_eq!(tl1.len(), tl2.len());
}

#[test]
fn multipass_raster_row_with_over_256_runs_tags_both_passes() {
    use std::fmt::Write as _;
    use stencilcraft_gcode::preview::MoveKind;

    let runs = 300usize;
    let mut text =
        String::from("; operation dense_raster (engrave)\n; 400 power, 2 passes, ramped\n");
    for (pass_power, _) in [(200u32, 1u32), (400u32, 2u32)] {
        for r in 0..runs {
            let x0 = r as f64 * 0.4;
            let x1 = x0 + 0.2;
            let _ = writeln!(text, "G0 X{x0:.4} Y0.0000");
            let _ = writeln!(text, "M4 S0");
            let _ = writeln!(text, "G1 X{x1:.4} Y0.0000 S{pass_power} F1000");
            text.push_str("M5\n");
        }
    }
    text.push_str("M5 ; tool off\nG0 X0 Y0 ; return to origin\n");

    let preview = parse(&text).unwrap();
    let full = preview.stats(None, 3000.0);
    assert_eq!(full.max_pass, 2);

    let pass1 = preview.stats(Some(1), 3000.0);
    let pass2 = preview.stats(Some(2), 3000.0);
    assert!(pass1.cut_length_mm > 0.0);
    assert!((pass1.cut_length_mm - pass2.cut_length_mm).abs() < 1e-6);

    let tl1 = preview.timeline(Some(1), 3000.0);
    let tl2 = preview.timeline(Some(2), 3000.0);
    // Pass 1 starts already at (0, 0) so its initial G0 is zero-length; pass 2 rapids back.
    let cuts_in = |tl: &stencilcraft_gcode::preview::PreviewTimeline| {
        tl.indices()
            .iter()
            .filter(|&&idx| preview.moves[idx].kind == MoveKind::Cut)
            .count()
    };
    assert_eq!(cuts_in(&tl1), runs);
    assert_eq!(cuts_in(&tl2), runs);
    assert_eq!(tl1.len(), 2 * runs - 1);
    assert_eq!(tl2.len(), 2 * runs);
}

#[test]
fn timeline_sampling_handles_interpolation_bounds_and_non_finite_times() {
    let text = "\
; operation cut (cut)
G0 X10 Y0
M3 S500
G1 X20 Y0 F600
M5
";
    let preview = parse(text).unwrap();
    let tl = preview.timeline(None, 3000.0);
    // Move 0: travel 10 mm @ 3000 = 0.2 s; Move 1: cut 10 mm @ 600 = 1.0 s; total = 1.2 s.
    assert_eq!(tl.len(), 2);
    assert!((tl.total_time_s() - 1.2).abs() < 1e-9);

    let start = tl.sample_at_time(&preview.moves, 0.0).unwrap();
    assert!((start.head.x - 0.0).abs() < 1e-9);
    assert_eq!(start.active_move, 0);

    let mid_cut = tl.sample_at_time(&preview.moves, 0.7).unwrap();
    assert_eq!(mid_cut.active_move, 1);
    assert!((mid_cut.head.x - 15.0).abs() < 1e-9);
    assert!((mid_cut.move_fraction - 0.5).abs() < 1e-9);

    let end = tl.sample_at_time(&preview.moves, 99.0).unwrap();
    assert!((end.head.x - 20.0).abs() < 1e-9);
    assert!((end.elapsed_s - 1.2).abs() < 1e-9);

    let nan = tl.sample_at_time(&preview.moves, f64::NAN).unwrap();
    assert_eq!(nan.elapsed_s, 0.0);
    let neg = tl.sample_at_time(&preview.moves, -5.0).unwrap();
    assert_eq!(neg.elapsed_s, 0.0);

    assert_eq!(tl.step_at_time(0.0), 0);
    assert_eq!(tl.step_at_time(0.1), 1);
    assert_eq!(tl.step_at_time(0.7), 2);
    assert_eq!(tl.step_at_time(1.2), 2);
    assert_eq!(tl.completed_steps(0.0), 0);
    assert_eq!(tl.completed_steps(0.1), 0);
    assert_eq!(tl.completed_steps(0.2), 1);
    assert_eq!(tl.completed_steps(0.7), 1);
    assert_eq!(tl.completed_steps(1.2), 2);
    assert!((tl.time_at_step(0) - 0.0).abs() < 1e-9);
    assert!((tl.time_at_step(1) - 0.2).abs() < 1e-9);
    assert!((tl.time_at_step(2) - 1.2).abs() < 1e-9);
}

#[test]
fn modal_feed_persists_across_operation_header() {
    let preview = parse("F600\n; operation cut (cut)\nM3 S500\nG1 X10 Y0\nM5\n").unwrap();
    assert_eq!(preview.moves.len(), 1);
    assert_eq!(preview.moves[0].feed_mm_per_min, Some(600.0));
    assert!((preview.moves[0].duration_s(3000.0) - 1.0).abs() < 1e-9);
}
