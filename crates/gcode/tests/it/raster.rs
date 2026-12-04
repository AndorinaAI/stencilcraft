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

fn image_with_pixels(
    doc: &mut stencilcraft_doc::Document,
    width_px: u32,
    height_px: u32,
    pixels: Vec<u8>,
    width_mm: f64,
    height_mm: f64,
) -> Result<u64, Box<dyn std::error::Error>> {
    let image = stencilcraft_raster::RgbaImage::from_raw(width_px, height_px, pixels)
        .ok_or("pixel buffer")?;
    let png = stencilcraft_raster::encode_png_base64(&image)?;
    Ok(doc.push_image(RasterImage {
        id: 0,
        name: "img".to_string(),
        x_mm: 0.0,
        y_mm: 0.0,
        width_mm,
        height_mm,
        width_px,
        height_px,
        png_base64: png.into(),
        original_png_base64: None,
    })?)
}

#[test]
fn all_white_image_exports_no_laser_on_move() -> Result<(), Box<dyn std::error::Error>> {
    let mut doc = doc_with_layers();
    let white = image_with_pixels(&mut doc, 2, 2, vec![255; 16], 4.0, 4.0)?;
    doc.operations.push(raster_op(vec![white]));
    let report = export_report(&doc, &GcodeSettings::default())?;
    assert!(!report.text.contains(" S500 "), "{}", report.text);
    Ok(())
}

#[test]
fn grayscale_emits_off_and_on_power() -> Result<(), Box<dyn std::error::Error>> {
    let mut doc = doc_with_layers();
    let gray = image_with_pixels(
        &mut doc,
        2,
        1,
        vec![255, 255, 255, 255, 0, 0, 0, 255],
        4.0,
        2.0,
    )?;
    let mut engrave = raster_op(vec![gray]);
    engrave.settings.raster.as_mut().unwrap().mode = RasterMode::Grayscale;
    doc.operations.push(engrave);
    let report = export_report(&doc, &GcodeSettings::default())?;
    assert!(report.text.contains(" S0 "), "{}", report.text);
    assert!(report.text.contains(" S500 "), "{}", report.text);
    Ok(())
}

#[test]
fn hostile_image_data_is_an_error() -> Result<(), Box<dyn std::error::Error>> {
    let mut doc = doc_with_layers();
    let bad = image_with_pixels(&mut doc, 1, 1, vec![0, 0, 0, 255], 1.0, 1.0)?;
    if let Some(image) = doc.images.iter_mut().find(|image| image.id == bad) {
        image.png_base64 = "not a png".into();
    }
    doc.operations.push(raster_op(vec![bad]));
    let error = export_report(&doc, &GcodeSettings::default()).unwrap_err();
    assert!(error.to_string().contains("raster"), "{error}");
    Ok(())
}

#[test]
fn oversized_grid_is_an_error() -> Result<(), Box<dyn std::error::Error>> {
    let mut doc = doc_with_layers();
    let image = image_with_pixels(&mut doc, 1, 1, vec![0, 0, 0, 255], 2_000.0, 200.0)?;
    let mut engrave = raster_op(vec![image]);
    engrave.settings.raster.as_mut().unwrap().line_interval_mm = 0.02;
    doc.operations.push(engrave);
    let error = export_report(&doc, &GcodeSettings::default()).unwrap_err();
    assert!(error.to_string().to_lowercase().contains("operation"));
    Ok(())
}

#[test]
fn a_fully_transparent_image_emits_no_burn_and_warns() -> Result<(), Box<dyn std::error::Error>> {
    let mut doc = doc_with_layers();
    let pixels = stencilcraft_raster::RgbaImage::from_raw(2, 2, vec![0; 16]).ok_or("2x2 pixels")?;
    let png = stencilcraft_raster::encode_png_base64(&pixels)?;
    let image = doc.push_image(RasterImage {
        id: 0,
        name: "clear".to_string(),
        x_mm: 0.0,
        y_mm: 0.0,
        width_mm: 4.0,
        height_mm: 4.0,
        width_px: 2,
        height_px: 2,
        png_base64: png.into(),
        original_png_base64: None,
    })?;
    doc.operations.push(raster_op(vec![image]));

    let report = export_report(&doc, &GcodeSettings::default())?;
    assert!(
        report.text.lines().all(|line| !line.starts_with("G1 ")),
        "transparent pixels emit no burn move:\n{}",
        report.text
    );
    assert!(
        report
            .warnings
            .iter()
            .any(|warning| warning.contains("no scan line")),
        "the skip is reported: {:?}",
        report.warnings
    );
    Ok(())
}
