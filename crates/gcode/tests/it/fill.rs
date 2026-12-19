//! Sweep fill end to end through the Phase 3 dispatch.

use super::{doc_with_layers, op};
use stencilcraft_doc::{OperationKind, Strategy, SweepSettings};
use stencilcraft_gcode::{GcodeSettings, export_report};

fn square(doc: &mut stencilcraft_doc::Document) -> Result<u64, Box<dyn std::error::Error>> {
    let mut path = kurbo::BezPath::new();
    path.move_to((0.0, 0.0));
    path.line_to((10.0, 0.0));
    path.line_to((10.0, 10.0));
    path.line_to((0.0, 10.0));
    path.close_path();
    Ok(doc.push_shape(0, path)?.id)
}

fn fill_op(members: Vec<u64>) -> stencilcraft_doc::Operation {
    let mut engrave = op(1, "engrave", OperationKind::Engrave, members);
    engrave.settings.power = 50.0;
    engrave.settings.speed_mm_per_min = 1000.0;
    engrave.settings.strategy = Some(Strategy::Fill);
    engrave.settings.fill = Some(SweepSettings {
        line_interval_mm: 2.0,
        angle_deg: 0.0,
        bidirectional: true,
        overscan_mm: 1.0,
        cross_hatch: false,
        flatten_tolerance_mm: 0.01,
    });
    engrave
}

#[test]
fn engrave_with_fill_sweeps_the_region() -> Result<(), Box<dyn std::error::Error>> {
    let mut doc = doc_with_layers();
    let shape = square(&mut doc)?;
    doc.operations.push(fill_op(vec![shape]));

    let report = export_report(&doc, &GcodeSettings::default())?;
    assert!(report.warnings.is_empty(), "{:?}", report.warnings);
    let feeds = report.text.matches("\nG1 ").count();
    assert!(
        feeds > 3,
        "the region is swept in several lines:\n{}",
        report.text
    );
    assert!(
        report.text.contains(" S500 "),
        "the operation power reaches every stroke"
    );
    assert!(
        report.text.contains(" S0 F"),
        "overscan runs at feed with the laser off"
    );
    Ok(())
}

#[test]
fn engrave_without_fill_settings_keeps_tracing_the_closed_outline()
-> Result<(), Box<dyn std::error::Error>> {
    let mut doc = doc_with_layers();
    let shape = square(&mut doc)?;
    doc.operations
        .push(op(1, "engrave", OperationKind::Engrave, vec![shape]));

    let report = export_report(&doc, &GcodeSettings::default())?;
    assert!(report.warnings.is_empty(), "{:?}", report.warnings);
    assert_eq!(
        report.text.matches("\nG1 ").count(),
        4,
        "a closed square is traced as its four edges, not swept:\n{}",
        report.text
    );
    Ok(())
}

#[test]
fn engrave_without_fill_settings_keeps_tracing_the_open_path()
-> Result<(), Box<dyn std::error::Error>> {
    let mut doc = doc_with_layers();
    let shape = open_square(&mut doc)?;
    doc.operations
        .push(op(1, "engrave", OperationKind::Engrave, vec![shape]));

    let report = export_report(&doc, &GcodeSettings::default())?;
    assert!(
        report.warnings.is_empty(),
        "an open path is traced, not skipped: {:?}",
        report.warnings
    );
    assert!(report.text.matches("\nG1 ").count() >= 3, "{}", report.text);
    Ok(())
}

#[test]
fn fill_export_previews_as_many_scan_paths() -> Result<(), Box<dyn std::error::Error>> {
    let mut doc = doc_with_layers();
    let shape = square(&mut doc)?;
    doc.operations.push(fill_op(vec![shape]));

    let report = export_report(&doc, &GcodeSettings::default())?;
    let preview = stencilcraft_gcode::preview::parse(&report.text)?;
    let paths = preview.operations[0].paths.len();
    assert!(
        paths > 3,
        "the G-code preview shows the fill sweep as scan paths, got {paths}"
    );
    // Every scan line is one burn run; the overscan feeds are `G1 … S0` and must
    // not inflate the preview's path count.
    let burns = report
        .text
        .lines()
        .filter(|line| line.starts_with("G1 ") && !line.contains(" S0 "))
        .count();
    assert_eq!(
        paths, burns,
        "preview paths must equal the burning scan lines:\n{}",
        report.text
    );
    assert!(
        report.text.contains(" S0 "),
        "the fixture exercises laser-off overscan feeds"
    );
    Ok(())
}

fn open_square(doc: &mut stencilcraft_doc::Document) -> Result<u64, Box<dyn std::error::Error>> {
    let mut path = kurbo::BezPath::new();
    path.move_to((0.0, 0.0));
    path.line_to((10.0, 0.0));
    path.line_to((10.0, 10.0));
    path.line_to((0.0, 10.0));
    Ok(doc.push_shape(0, path)?.id)
}

fn burn_lines(text: &str) -> usize {
    text.lines()
        .filter(|line| line.starts_with("G1 ") && !line.contains(" S0 "))
        .count()
}

#[test]
fn fill_skips_an_open_path_with_a_warning() -> Result<(), Box<dyn std::error::Error>> {
    let mut doc = doc_with_layers();
    let shape = open_square(&mut doc)?;
    doc.operations.push(fill_op(vec![shape]));

    let report = export_report(&doc, &GcodeSettings::default())?;
    assert!(
        report
            .warnings
            .iter()
            .any(|warning| warning.contains("no closed region")),
        "an open path must warn instead of tracing: {:?}",
        report.warnings
    );
    assert_eq!(
        burn_lines(&report.text),
        0,
        "an open path must not be traced as an outline:\n{}",
        report.text
    );
    let preview = stencilcraft_gcode::preview::parse(&report.text)?;
    assert!(
        preview.operations[0].paths.is_empty(),
        "the preview must not show a silhouette for a skipped Fill"
    );
    Ok(())
}

#[test]
fn fill_skips_a_closed_path_with_too_few_points() -> Result<(), Box<dyn std::error::Error>> {
    let mut doc = doc_with_layers();
    let mut path = kurbo::BezPath::new();
    path.move_to((0.0, 0.0));
    path.line_to((10.0, 0.0));
    path.close_path();
    let shape = doc.push_shape(0, path)?.id;
    doc.operations.push(fill_op(vec![shape]));

    let report = export_report(&doc, &GcodeSettings::default())?;
    assert!(
        report
            .warnings
            .iter()
            .any(|warning| warning.contains("no closed region")),
        "a two-point closed path has no region: {:?}",
        report.warnings
    );
    assert_eq!(burn_lines(&report.text), 0);
    Ok(())
}

#[test]
fn fill_still_sweeps_the_closed_path_next_to_an_open_one() -> Result<(), Box<dyn std::error::Error>>
{
    let mut doc = doc_with_layers();
    let closed = square(&mut doc)?;
    let mut open = kurbo::BezPath::new();
    open.move_to((20.0, 0.0));
    open.line_to((30.0, 0.0));
    open.line_to((30.0, 10.0));
    open.line_to((20.0, 10.0));
    let open = doc.push_shape(0, open)?.id;
    doc.operations.push(fill_op(vec![closed, open]));

    let report = export_report(&doc, &GcodeSettings::default())?;
    assert!(
        report
            .warnings
            .iter()
            .any(|warning| warning.contains("no closed region")),
        "the open member warns: {:?}",
        report.warnings
    );
    assert!(
        burn_lines(&report.text) > 3,
        "the closed member still fills:\n{}",
        report.text
    );
    assert!(
        !report.text.contains("X20.0000") && !report.text.contains("X30.0000"),
        "the open member is never traced:\n{}",
        report.text
    );
    Ok(())
}
