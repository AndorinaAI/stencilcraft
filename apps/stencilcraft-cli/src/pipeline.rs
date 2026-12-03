//! The `run` pipeline: load → (kerf) → (tile) → export.
//!
//! Splitting the load/transform/export core from `run`'s argument handling keeps
//! the logic testable without shelling out and keeps `main.rs` thin.

use stencilcraft_doc::Document;
use stencilcraft_gcode::GcodeSettings;

pub enum ExportKind {
    Svg,
    Svgz,
    Dxf,
    Gcode,
    Pdf,
    Png,
    Jpeg,
}

impl ExportKind {
    /// `.svg`, `.svgz`, `.dxf`, `.gcode` by extension, defaulting to SVG — and honest about
    /// which one it picked, per the CLI's message contract.
    pub fn from_filename(name: &str) -> (Self, String) {
        let extension = std::path::Path::new(name)
            .extension()
            .and_then(std::ffi::OsStr::to_str)
            .unwrap_or_default();
        let kind = craft_file_formats::from_extension(extension);
        let output = match kind {
            Some(craft_file_formats::Format::Dxf) => Self::Dxf,
            Some(craft_file_formats::Format::Pdf) => Self::Pdf,
            Some(craft_file_formats::Format::Png) => Self::Png,
            Some(craft_file_formats::Format::Jpeg) => Self::Jpeg,
            Some(craft_file_formats::Format::Gcode) => Self::Gcode,
            Some(craft_file_formats::Format::Svg) => Self::Svg,
            Some(craft_file_formats::Format::Svgz) => Self::Svgz,
            _ => return (Self::Svg, format!("{name}.svg")),
        };
        (output, name.to_string())
    }
}

/// Tile geometry, parsed from `WxH` with an independent overlap request and an
/// optional registration-mark stamp.
pub struct Tiling {
    pub sheet_w: f64,
    pub sheet_h: f64,
    pub overlap: f64,
    pub prefix: String,
    pub marks: bool,
}

#[derive(Debug, thiserror::Error)]
pub enum PipelineError {
    #[error("{0}")]
    User(String),
}

/// Load a document, then operate:
/// 1. if `kerf_mm` is Some, kerf-compensate into a derived document;
/// 2. if `tiling` is Some, produce per-sheet documents and export each one;
/// 3. otherwise export the single document.
///
/// The lines to print plus any warnings the exporter raised (skipped operations, clamped passes).
#[derive(Debug, Clone, PartialEq)]
pub struct PipelineOutput {
    pub lines: Vec<String>,
    pub warnings: Vec<String>,
}

/// Returns human-readable one-line reports, one per exported file.
pub fn run_pipeline(
    doc: &Document,
    kerf_mm: Option<f64>,
    kerf_options: &stencilcraft_kerf::OffsetOptions,
    tiling: Option<&Tiling>,
    export_base: &str,
    gcode: &GcodeSettings,
    dpi: f64,
) -> Result<PipelineOutput, PipelineError> {
    let compensated = match kerf_mm {
        Some(k) => {
            let mut with_setting = doc.clone();
            with_setting.kerf.width_mm = k;
            Some(
                stencilcraft_kerf::apply_with(&with_setting, kerf_options)
                    .map_err(|e| PipelineError::User(e.to_string()))?,
            )
        }
        None => None,
    };
    let working = compensated.as_ref().unwrap_or(doc);

    let Some(tiling) = tiling else {
        let warnings = render(working, export_base, gcode, dpi)?;
        return Ok(PipelineOutput {
            lines: vec![format!(
                "exported: {export_base} (kerf {:.3} mm)",
                working.kerf.width_mm
            )],
            warnings,
        });
    };

    let options = stencilcraft_tiling::SheetOptions {
        sheet_w: tiling.sheet_w,
        sheet_h: tiling.sheet_h,
        overlap_mm: tiling.overlap,
        marks: tiling.marks,
    };
    let pieces = stencilcraft_tiling::tile_document_with(working, &options)
        .map_err(|e| PipelineError::User(e.to_string()))?;
    let mut reports = Vec::with_capacity(pieces.len());
    for (i, piece) in pieces.iter().enumerate() {
        let tile_name = format!("{}-{i:02}.svg", tiling.prefix);
        let text = stencilcraft_import::write_document(piece, "svg", 300.0)
            .map_err(|e| PipelineError::User(e.to_string()))?;
        std::fs::write(&tile_name, text)
            .map_err(|e| PipelineError::User(format!("{tile_name}: {e}")))?;
        reports.push(format!(
            "tile {i}: {tile_name} ({} × {} mm, {} shapes)",
            piece.board.width_mm,
            piece.board.height_mm,
            piece.shape_count()
        ));
    }
    reports.push(format!(
        "exported {} tiles: base {} (kerf {:.3} mm, overlap {:.1} mm)",
        pieces.len(),
        tiling.prefix,
        working.kerf.width_mm,
        tiling.overlap
    ));
    Ok(PipelineOutput {
        lines: reports,
        warnings: Vec::new(),
    })
}

fn render(
    doc: &Document,
    path: &str,
    gcode: &GcodeSettings,
    dpi: f64,
) -> Result<Vec<String>, PipelineError> {
    let (kind, final_name) = ExportKind::from_filename(path);
    let user = |e: &dyn std::fmt::Display| PipelineError::User(e.to_string());
    let (text, warnings) = match kind {
        ExportKind::Pdf => (
            stencilcraft_import::write_document(doc, "pdf", dpi).map_err(|e| user(&e))?,
            Vec::new(),
        ),
        ExportKind::Png => (
            stencilcraft_import::write_document(doc, "png", dpi).map_err(|e| user(&e))?,
            Vec::new(),
        ),
        ExportKind::Jpeg => (
            stencilcraft_import::write_document(doc, "jpg", dpi).map_err(|e| user(&e))?,
            Vec::new(),
        ),
        ExportKind::Svg => (
            stencilcraft_import::write_document(doc, "svg", dpi).map_err(|e| user(&e))?,
            Vec::new(),
        ),
        ExportKind::Svgz => (
            stencilcraft_import::write_document(doc, "svgz", dpi).map_err(|e| user(&e))?,
            Vec::new(),
        ),
        ExportKind::Dxf => (
            stencilcraft_import::write_document(doc, "dxf", dpi).map_err(|e| user(&e))?,
            Vec::new(),
        ),
        ExportKind::Gcode => {
            let report = stencilcraft_gcode::export_report(doc, gcode).map_err(|e| user(&e))?;
            (report.text.into_bytes(), report.warnings)
        }
    };
    std::fs::write(&final_name, text)
        .map_err(|e| PipelineError::User(format!("{final_name}: {e}")))?;
    Ok(warnings)
}

/// Parse `400x600` (mm, case-insensitive x).
pub fn parse_sheet_size(s: &str) -> Result<(f64, f64), PipelineError> {
    let (w, h) = s.split_once(['x', 'X']).ok_or_else(|| {
        PipelineError::User(format!("--tile-sheet {s}: expected WxH (e.g. 400x600)"))
    })?;
    let w: f64 = w
        .trim()
        .parse()
        .map_err(|_| PipelineError::User(format!("--tile-sheet {s}: bad width")))?;
    let h: f64 = h
        .trim()
        .parse()
        .map_err(|_| PipelineError::User(format!("--tile-sheet {s}: bad height")))?;
    if !(w.is_finite() && h.is_finite() && w > 0.0 && h > 0.0) {
        return Err(PipelineError::User(format!(
            "--tile-sheet {s}: must be positive"
        )));
    }
    Ok((w, h))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sheet_sizes_parse() {
        assert_eq!(parse_sheet_size("400x600").unwrap(), (400.0, 600.0));
        assert_eq!(parse_sheet_size("300 X 200").unwrap(), (300.0, 200.0));
        assert!(parse_sheet_size("400").is_err());
        assert!(parse_sheet_size("-5x600").is_err());
    }

    #[test]
    fn export_kind_by_suffix() {
        let (kind, name) = ExportKind::from_filename("out.dxf");
        assert!(matches!(kind, ExportKind::Dxf));
        assert_eq!(name, "out.dxf");
        let (kind, name) = ExportKind::from_filename("out");
        assert!(matches!(kind, ExportKind::Svg));
        assert_eq!(name, "out.svg");
    }

    #[test]
    fn pipeline_exports_svg_to_tmp() {
        use stencilcraft_testkit as tk;
        let dir = std::env::temp_dir().join("sc-pipeline-tests");
        std::fs::create_dir_all(&dir).unwrap();
        std::env::set_current_dir(&dir).unwrap();
        let out = dir.join("pipe").to_string_lossy().into_owned();
        let report = run_pipeline(
            &tk::simple_square(),
            None,
            &Default::default(),
            None,
            &out,
            &GcodeSettings::default(),
            96.0,
        )
        .unwrap();
        assert_eq!(report.lines.len(), 1);
        assert!(report.warnings.is_empty());
        let svg_name = ExportKind::from_filename(&out).1;
        let text = std::fs::read_to_string(&svg_name).unwrap();
        assert!(text.contains("stencilcraft-cut"));
    }

    #[test]
    fn pipeline_tiles_into_files() {
        use stencilcraft_testkit as tk;
        let dir = std::env::temp_dir().join("sc-pipeline-tests");
        std::fs::create_dir_all(&dir).unwrap();
        std::env::set_current_dir(&dir).unwrap();
        let tiling = Tiling {
            sheet_w: 300.0,
            sheet_h: 300.0,
            overlap: 10.0,
            prefix: dir.join("t").to_string_lossy().into_owned(),
            marks: false,
        };
        let reports = run_pipeline(
            &tk::big_diagonal(),
            Some(0.2),
            &Default::default(),
            Some(&tiling),
            "ignored",
            &GcodeSettings::default(),
            96.0,
        )
        .unwrap();
        // The diagonal misses the top-left sheet, which is not exported: 3 tiles
        // plus the summary line.
        assert_eq!(reports.lines.len(), 4);
        assert!(
            std::fs::read_to_string(format!("{}-00.svg", tiling.prefix))
                .unwrap()
                .contains("stencilcraft-cut")
        );
    }

    #[test]
    fn pipeline_rejects_bad_kerf() {
        use stencilcraft_testkit as tk;
        let r = run_pipeline(
            &tk::simple_square(),
            Some(-1.0),
            &Default::default(),
            None,
            "/tmp/never",
            &GcodeSettings::default(),
            96.0,
        );
        assert!(r.is_err());
    }
}
