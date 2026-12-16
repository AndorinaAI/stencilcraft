//! Hostile or corrupt input must error or clamp with a warning, never panic or hang.
//!
//! Requirement coverage (each OUT ID has at least one test that fails on regression):
//! - OUT-01 per-operation power/feed/passes: `cut_and_engrave_emit_their_own_power_feed_and_passes` (03-05)
//! - OUT-02 operation order and shared geometry: `shared_shape_emits_once_per_operation_in_order` (03-05)
//! - OUT-03 desktop/CLI/MCP parity: `export_gcode_parity_across_desktop_cli_and_mcp` (03-06)
//! - OUT-04 save/reload reproducibility: `save_reload_export_is_byte_identical` (03-07)
//! - OUT-05 driverless tools skipped: `driverless_operations_are_skipped_with_one_warning` (03-05)
//! - OUT-06 warnings and clamps: `passes_above_max_clamp_and_tiny_speed_errors` (03-05),
//!   `passes_above_max_clamp_for_one_operation` (03-07)

use super::*;

fn one_op_doc(kind: OperationKind, settings: OperationSettings) -> Document {
    let mut doc = doc_with_layers();
    let id = push_line(&mut doc, 0.0, 0.0, 10.0, 0.0);
    doc.operations
        .push(with_settings(1, "op", kind, vec![id], settings));
    doc
}

#[test]
fn document_validation_rejects_hostile_settings() -> Result<(), Box<dyn std::error::Error>> {
    let base = OperationSettings {
        power: 50.0,
        speed_mm_per_min: 1000.0,
        passes: 1,
        ..Default::default()
    };
    let cases = [
        OperationSettings {
            power: f64::NAN,
            ..base.clone()
        },
        OperationSettings {
            power: f64::INFINITY,
            ..base.clone()
        },
        OperationSettings {
            power: -1.0,
            ..base.clone()
        },
        OperationSettings {
            power: 101.0,
            ..base.clone()
        },
        OperationSettings {
            speed_mm_per_min: f64::NAN,
            ..base.clone()
        },
        OperationSettings {
            speed_mm_per_min: -5.0,
            ..base.clone()
        },
        OperationSettings {
            passes: 0,
            ..base.clone()
        },
    ];
    for settings in cases {
        let doc = one_op_doc(OperationKind::Cut, settings);
        let error = export_report(&doc, &GcodeSettings::default())
            .expect_err("hostile settings must be rejected");
        assert!(
            matches!(error, stencilcraft_gcode::GcodeError::Invalid(_)),
            "expected a document-model error, got {error:?}"
        );
    }
    Ok(())
}

#[test]
fn zero_speed_falls_back_and_tiny_speed_errors() -> Result<(), Box<dyn std::error::Error>> {
    let zero = one_op_doc(
        OperationKind::Cut,
        OperationSettings {
            power: 50.0,
            speed_mm_per_min: 0.0,
            passes: 1,
            ..Default::default()
        },
    );
    let report = export_report(
        &zero,
        &GcodeSettings {
            feed_mm_per_min: 1200.0,
            ..Default::default()
        },
    )?;
    assert!(report.text.contains("F1200"), "{}", report.text);

    let tiny = one_op_doc(
        OperationKind::Cut,
        OperationSettings {
            power: 50.0,
            speed_mm_per_min: 0.0001,
            passes: 1,
            ..Default::default()
        },
    );
    let error =
        export_report(&tiny, &GcodeSettings::default()).expect_err("tiny speed must be an error");
    let message = error.to_string();
    assert!(
        message.contains("op"),
        "error must name the operation: {message}"
    );
    Ok(())
}

#[test]
fn passes_above_max_clamp_for_one_operation() -> Result<(), Box<dyn std::error::Error>> {
    let mut doc = doc_with_layers();
    let many_shape = push_line(&mut doc, 0.0, 0.0, 10.0, 0.0);
    let few_shape = push_line(&mut doc, 0.0, 20.0, 10.0, 20.0);
    doc.operations.push(with_settings(
        1,
        "many",
        OperationKind::Cut,
        vec![many_shape],
        OperationSettings {
            power: 50.0,
            speed_mm_per_min: 1000.0,
            passes: 25,
            ..Default::default()
        },
    ));
    doc.operations.push(with_settings(
        2,
        "few",
        OperationKind::Cut,
        vec![few_shape],
        OperationSettings {
            power: 50.0,
            speed_mm_per_min: 1000.0,
            passes: 3,
            ..Default::default()
        },
    ));
    let report = export_report(&doc, &GcodeSettings::default())?;
    let many = operation_block(&report.text, "many").expect("many block");
    let few = operation_block(&report.text, "few").expect("few block");
    assert_eq!(many.matches("G1 ").count(), MAX_PASSES as usize, "{many}");
    assert_eq!(few.matches("G1 ").count(), 3, "{few}");
    assert_eq!(report.warnings.len(), 1, "{:?}", report.warnings);
    assert!(report.warnings[0].contains("many"), "{:?}", report.warnings);
    Ok(())
}

#[test]
fn hostile_operation_name_is_sanitized() -> Result<(), Box<dyn std::error::Error>> {
    let mut doc = doc_with_layers();
    let id = push_line(&mut doc, 0.0, 0.0, 10.0, 0.0);
    let name = "cut\n!?~\u{e9}";
    doc.operations.push(with_settings(
        1,
        name,
        OperationKind::Cut,
        vec![id],
        OperationSettings {
            power: 50.0,
            speed_mm_per_min: 1000.0,
            passes: 1,
            ..Default::default()
        },
    ));
    let text = export_report(&doc, &GcodeSettings::default())?.text;
    assert_eq!(
        text.lines()
            .filter(|line| line.contains("; operation "))
            .count(),
        1,
        "the name must not create extra comment lines"
    );
    assert!(!text.contains('!'), "{text}");
    assert!(!text.contains('?'), "{text}");
    assert!(!text.contains('~'), "{text}");
    assert!(!text.contains('\u{e9}'), "{text}");
    Ok(())
}

#[test]
fn large_job_exports_within_caps() -> Result<(), Box<dyn std::error::Error>> {
    let mut doc = doc_with_layers();
    let mut ids = Vec::new();
    for i in 0..200 {
        let y = f64::from(i);
        ids.push(push_line(&mut doc, 0.0, y, 10.0, y));
    }
    for i in 0..50 {
        doc.operations.push(with_settings(
            i + 1,
            &format!("op{i}"),
            OperationKind::Cut,
            ids.clone(),
            OperationSettings {
                power: 50.0,
                speed_mm_per_min: 1000.0,
                passes: 10,
                ..Default::default()
            },
        ));
    }
    let report = export_report(&doc, &GcodeSettings::default())?;
    assert!(
        report.text.len() > 5_000_000,
        "large export produced only {} bytes",
        report.text.len()
    );
    Ok(())
}
