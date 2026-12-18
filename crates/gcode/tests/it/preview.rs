//! The preview parser pins the dialect the writer emits (OUT-01, OUT-02, OUT-06).

use stencilcraft_gcode::preview::{PreviewError, PreviewStatus, parse, parse_with_warnings};

#[test]
fn parses_the_default_golden_into_two_operations() -> Result<(), Box<dyn std::error::Error>> {
    let preview = parse_with_warnings(super::GOLDEN_DEFAULT, &[])?;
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

    // The engrave member is an open line and Fill needs a closed region: the parser
    // reports the operation as empty, not as a traced outline. Without the writer's
    // warnings the reason is generic (see empty_operations_take_their_warning_reason).
    let engrave = &preview.operations[1];
    assert_eq!(engrave.name, "engrave");
    assert_eq!(engrave.kind, "engrave");
    assert_eq!(
        engrave.status,
        PreviewStatus::Empty("no path emitted".to_string())
    );
    assert_eq!(engrave.paths.len(), 0);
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
}
