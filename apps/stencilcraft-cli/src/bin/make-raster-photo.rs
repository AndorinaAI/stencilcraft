//! Regenerates `examples/phase6/raster-photo.stencilcraft` and its G-code golden.
//!
//! The source is `examples/phase6/assets/cat-photo.png`, a real CC0 cat photograph (see
//! `ASSETS.md`). It enters the document through `stencilcraft_import::import_bytes`, the
//! same path a user's Import ▸ Image… takes, and is engraved as a Raster with a 1 mm
//! interval. `cargo run -p stencilcraft-cli --bin make-raster-photo` rewrites both files;
//! review the diff by hand.

use stencilcraft_doc::{OperationKind, OperationSettings, RasterSettings, Strategy};
use stencilcraft_engine::document::DocumentCommand;
use stencilcraft_engine::{Command, Engine};

const ASSET: &str = "examples/phase6/assets/cat-photo.png";

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let png = std::fs::read(ASSET)?;
    // 300 dpi, exactly what the desktop's Import ▸ Image… uses.
    let options = stencilcraft_import::ImportOptions {
        dpi: 300.0,
        ..Default::default()
    };
    let doc = stencilcraft_import::import_bytes(&png, ASSET, &options)?;
    let image = doc.images.first().ok_or("the PNG imports as an image")?.id;
    let mut engine = Engine::new(doc);
    engine.run(Command::Document(DocumentCommand::OperationCreate {
        name: "cat photo".to_string(),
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
