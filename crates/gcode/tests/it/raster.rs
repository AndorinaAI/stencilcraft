//! Raster strategy end to end: image pixels become power-modulated scan lines.

use super::{doc_with_layers, op};
use stencilcraft_doc::{
    DitherMethod, OperationKind, RasterImage, RasterMode, RasterSettings, Strategy,
};
use stencilcraft_gcode::{GcodeSettings, export_report};

fn checkerboard(doc: &mut stencilcraft_doc::Document) -> Result<u64, Box<dyn std::error::Error>> {
    let pixels = stencilcraft_raster::RgbaImage::from_raw(
        2,
        2,
        vec![
            255, 255, 255, 255, 0, 0, 0, 255, 0, 0, 0, 255, 255, 255, 255, 255,
        ],
    )
    .ok_or("2x2 pixels")?;
    let png = stencilcraft_raster::encode_png_base64(&pixels)?;
    Ok(doc.push_image(RasterImage {
        id: 0,
        name: "checker".to_string(),
        x_mm: 0.0,
        y_mm: 0.0,
        width_mm: 4.0,
        height_mm: 4.0,
        width_px: 2,
        height_px: 2,
        png_base64: png.into(),
        original_png_base64: None,
    })?)
}

fn raster_op(members: Vec<u64>) -> stencilcraft_doc::Operation {
    let mut engrave = op(1, "raster", OperationKind::Engrave, members);
    engrave.settings.power = 50.0;
    engrave.settings.speed_mm_per_min = 1000.0;
    engrave.settings.strategy = Some(Strategy::Raster);
    engrave.settings.raster = Some(RasterSettings {
        line_interval_mm: 2.0,
        mode: RasterMode::Threshold,
        threshold: 128,
        min_power_pct: 0.0,
        max_power_pct: 100.0,
        invert: false,
        scan_angle_deg: 0.0,
        bidirectional: true,
        overscan_mm: 0.0,
        dither: DitherMethod::Bayer,
    });
    engrave
}

#[test]
fn raster_exports_power_and_darkness() -> Result<(), Box<dyn std::error::Error>> {
    let mut doc = doc_with_layers();
    let image = checkerboard(&mut doc)?;
    doc.operations.push(raster_op(vec![image]));

    let report = export_report(&doc, &GcodeSettings::default())?;
    assert!(report.warnings.is_empty(), "{:?}", report.warnings);
    assert!(
        report.text.contains(" S500 "),
        "dark cells burn at the operation power:\n{}",
        report.text
    );
    assert!(
        report.text.contains("G0 X"),
        "white cells are skipped by rapids:\n{}",
        report.text
    );
    assert!(
        report.text.matches("\nG1 ").count() > 1,
        "both rows are scanned"
    );
    Ok(())
}

#[test]
fn raster_without_an_image_warns() -> Result<(), Box<dyn std::error::Error>> {
    let mut doc = doc_with_layers();
    doc.operations.push(raster_op(Vec::new()));
    let report = export_report(&doc, &GcodeSettings::default())?;
    assert_eq!(report.warnings.len(), 1);
    assert!(
        report.warnings[0].contains("no image"),
        "{:?}",
        report.warnings
    );
    assert!(!report.text.contains(" S500 "));
    Ok(())
}

#[test]
fn raster_export_is_deterministic() -> Result<(), Box<dyn std::error::Error>> {
    let mut doc = doc_with_layers();
    let image = checkerboard(&mut doc)?;
    doc.operations.push(raster_op(vec![image]));
    let first = export_report(&doc, &GcodeSettings::default())?;
    let second = export_report(&doc, &GcodeSettings::default())?;
    assert_eq!(first.text, second.text);
    Ok(())
}
