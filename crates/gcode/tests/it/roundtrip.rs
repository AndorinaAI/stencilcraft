//! OUT-04: a saved job reopens with the same operation order and the same G-code bytes.

use super::*;

fn roundtrip_doc() -> Document {
    let mut doc = doc_with_layers();
    let shared = push_line(&mut doc, 0.0, 0.0, 10.0, 0.0);
    let _orphan = push_line(&mut doc, 0.0, 50.0, 10.0, 50.0);
    let eng = with_settings(
        1,
        "engrave",
        OperationKind::Engrave,
        vec![shared],
        OperationSettings {
            power: 20.0,
            speed_mm_per_min: 3000.0,
            passes: 2,
            ..Default::default()
        },
    );
    let score = with_settings(
        2,
        "score",
        OperationKind::Score,
        vec![shared],
        OperationSettings {
            power: 10.0,
            speed_mm_per_min: 900.0,
            passes: 3,
            ..Default::default()
        },
    );
    let cut = with_settings(
        3,
        "cut",
        OperationKind::Cut,
        vec![shared],
        OperationSettings {
            power: 80.0,
            speed_mm_per_min: 600.0,
            passes: 4,
            ..Default::default()
        },
    );
    doc.operations = vec![eng, score, cut];
    doc
}

#[test]
fn save_reload_export_is_byte_identical() -> Result<(), Box<dyn std::error::Error>> {
    let doc = roundtrip_doc();
    let json = doc.save_json()?;
    let loaded = Document::load_json(&json)?;
    let original = export_report(&doc, &GcodeSettings::default())?;
    let reloaded = export_report(&loaded, &GcodeSettings::default())?;
    assert_eq!(original.text, reloaded.text);
    assert_eq!(original.warnings, reloaded.warnings);

    let ids_original: Vec<u64> = doc.operations.iter().map(|op| op.id).collect();
    let ids_loaded: Vec<u64> = loaded.operations.iter().map(|op| op.id).collect();
    assert_eq!(ids_original, ids_loaded);
    let names_original: Vec<&str> = doc.operations.iter().map(|op| op.name.as_str()).collect();
    let names_loaded: Vec<&str> = loaded
        .operations
        .iter()
        .map(|op| op.name.as_str())
        .collect();
    assert_eq!(names_original, names_loaded);

    let engrave = original
        .text
        .find("; operation engrave (")
        .expect("engrave comment");
    let score = original
        .text
        .find("; operation score (")
        .expect("score comment");
    let cut = original
        .text
        .find("; operation cut (")
        .expect("cut comment");
    assert!(engrave < score && score < cut, "operation order changed");
    Ok(())
}

#[test]
fn example_document_loads_and_exports_stably() -> Result<(), Box<dyn std::error::Error>> {
    let path = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../examples/starter.stencilcraft"
    );
    let first_doc = stencilcraft_doc::load_from(path)?;
    let first = export_report(&first_doc, &GcodeSettings::default())?;
    let second_doc = stencilcraft_doc::load_from(path)?;
    let second = export_report(&second_doc, &GcodeSettings::default())?;
    assert_eq!(first.text, second.text);
    Ok(())
}

#[test]
fn save_json_is_deterministic() -> Result<(), Box<dyn std::error::Error>> {
    let doc = roundtrip_doc();
    assert_eq!(doc.save_json()?, doc.save_json()?);
    Ok(())
}
