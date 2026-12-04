//! Regenerates `examples/phase6/raster-photo.stencilcraft` and its G-code golden.
//!
//! The fixture is a 12 × 12 RGBA PNG built here (three grey bands and a transparent right
//! column), placed through the import path, then engraved as a Raster with a 1 mm interval
//! so each scanline sweeps one pixel row. `cargo run -p stencilcraft-cli --bin
//! make-raster-photo` rewrites both files; review the diff by hand.

use craft_raster_codecs::common::{Pixel, Pixels, encode_for_path};
use stencilcraft_doc::{OperationKind, OperationSettings, RasterSettings, Strategy};
use stencilcraft_engine::document::DocumentCommand;
use stencilcraft_engine::{Command, Engine};

const SIZE: u32 = 12;

fn photo() -> Pixels {
    Pixels::from_fn(SIZE, SIZE, |x, y| {
        if x == SIZE - 1 {
            return Pixel([0, 0, 0, 0]);
        }
        let value = match y {
            0..4 => 16,
            4..8 => 128,
            _ => 240,
        };
        Pixel([value, value, value, 255])
    })
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let png = encode_for_path("photo.png", &photo())?;
    let doc = stencilcraft_import::import_bytes(&png, "photo.png", &Default::default())?;
    let image = doc.images.first().ok_or("the PNG imports as an image")?.id;
    let mut engine = Engine::new(doc);
    engine.run(Command::Document(DocumentCommand::OperationCreate {
        name: "photo".to_string(),
        kind: OperationKind::Engrave,
        settings: OperationSettings {
            power: 80.0,
            speed_mm_per_min: 1500.0,
            strategy: Some(Strategy::Raster),
            raster: Some(RasterSettings {
                line_interval_mm: 1.0,
                ..RasterSettings::default()
            }),
            ..OperationSettings::default()
        },
        color: None,
        icon: None,
        members: vec![image],
    }))?;
    stencilcraft_doc::save_to(&engine.doc, "examples/phase6/raster-photo.stencilcraft")?;
    let report = stencilcraft_gcode::export_report(
        &engine.doc,
        &stencilcraft_gcode::GcodeSettings::default(),
    )?;
    std::fs::write("examples/phase6/expected/raster-photo.gcode", &report.text)?;
    for warning in &report.warnings {
        eprintln!("warning: {warning}");
    }
    Ok(())
}
