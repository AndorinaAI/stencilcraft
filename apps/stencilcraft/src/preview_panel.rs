//! Live G-code preview: a cached parse of the text the desktop would export, a legend
//! whose labels match the Operations row, and the overlay paths the canvas paints.

use craft_theme::TypeRole;
use craft_ui::contract::Show as _;
use craft_ui::display::Text;
use eframe::egui;
use stencilcraft_doc::{Document, Operation};
use stencilcraft_gcode::preview::{Preview, PreviewStatus};
use stencilcraft_gcode::{GcodeReport, GcodeSettings};

use crate::{StencilApp, export_gcode_text, i18n};

/// How long a changed document waits before the preview is recomputed, in seconds.
const DEBOUNCE_SECONDS: f64 = 0.15;

#[derive(Clone, PartialEq)]
struct PreviewKey {
    /// The engine instance: two documents can share a revision (both fresh ones are `0`).
    instance: u64,
    revision: u64,
    settings: GcodeSettings,
}

/// The cached preview state: updating, ready, or the export/parse error to show instead.
#[derive(Default)]
pub enum GcodePreviewState {
    /// A changed document is waiting out the debounce.
    #[default]
    Pending,
    /// The emitted program and its parsed preview.
    Ready {
        report: GcodeReport,
        preview: Preview,
    },
    /// The export or the parse failed; the overlay stays empty.
    Error(String),
}

/// The overlay built for one preview: the operation colours and line width it was drawn
/// with, so a colour or kerf change rebuilds it and an unchanged frame reuses it.
#[derive(Clone)]
struct CachedOverlay {
    colours: Vec<(u64, egui::Color32)>,
    width_mm: f32,
    paths: Vec<stencilcraft_ui_egui::GcodePreviewPath>,
}

/// The desktop's preview cache. It recomputes only when `(instance, revision, settings)` changes and
/// the debounce has elapsed, never once per frame. The painted overlay is cached beside it.
#[derive(Default)]
pub struct GcodePreviewCache {
    key: Option<PreviewKey>,
    state: GcodePreviewState,
    pending_since: Option<f64>,
    overlay: Option<CachedOverlay>,
    #[cfg(test)]
    computations: u32,
    #[cfg(test)]
    overlay_builds: u32,
}

impl GcodePreviewCache {
    /// Note the document's current key and, when it is new, wait out the debounce before
    /// recomputing. `now` is egui's frame time in seconds.
    pub fn refresh(
        &mut self,
        instance: u64,
        revision: u64,
        settings: &GcodeSettings,
        doc: &Document,
        now: f64,
    ) {
        let key = PreviewKey {
            instance,
            revision,
            settings: settings.clone(),
        };
        if self.key.as_ref() != Some(&key) {
            self.key = Some(key);
            self.state = GcodePreviewState::Pending;
            self.overlay = None;
            self.pending_since = Some(now);
            return;
        }
        if matches!(self.state, GcodePreviewState::Pending)
            && self
                .pending_since
                .is_some_and(|since| now - since >= DEBOUNCE_SECONDS)
        {
            self.compute(doc, settings);
        }
    }

    fn compute(&mut self, doc: &Document, settings: &GcodeSettings) {
        self.pending_since = None;
        self.overlay = None;
        #[cfg(test)]
        {
            self.computations += 1;
        }
        self.state = match export_gcode_text(doc, settings) {
            Err(error) => GcodePreviewState::Error(error.to_string()),
            Ok(report) => match stencilcraft_gcode::preview::parse_with_warnings(
                &report.text,
                &report.warnings,
            ) {
                Ok(preview) => GcodePreviewState::Ready { report, preview },
                Err(error) => GcodePreviewState::Error(format!("preview: {error}")),
            },
        };
    }

    /// Recompute now, skipping the debounce: a menu action wants the program this frame.
    pub fn refresh_now(&mut self, revision: u64, settings: &GcodeSettings, doc: &Document) {
        self.key = Some(PreviewKey {
            revision,
            settings: settings.clone(),
        });
        self.compute(doc, settings);
    }

    pub fn state(&self) -> &GcodePreviewState {
        &self.state
    }

    /// Whether a changed key is still waiting out the debounce.
    pub fn is_pending(&self) -> bool {
        matches!(self.state, GcodePreviewState::Pending)
    }

    #[cfg(test)]
    fn ready(&self) -> Option<(&GcodeReport, &Preview)> {
        match &self.state {
            GcodePreviewState::Ready { report, preview } => Some((report, preview)),
            GcodePreviewState::Pending | GcodePreviewState::Error(_) => None,
        }
    }

    /// The painted overlay, rebuilt only when the parsed preview, the operation colours or
    /// the line width changed. One `Vec` per emitted path lives here instead of one per frame.
    fn overlay(
        &mut self,
        doc: &Document,
        colours: &[(u64, egui::Color32)],
        width_mm: f32,
    ) -> &[stencilcraft_ui_egui::GcodePreviewPath] {
        if self
            .overlay
            .as_ref()
            .is_none_or(|cached| cached.colours != colours || cached.width_mm != width_mm)
        {
            let built = match &self.state {
                GcodePreviewState::Ready { preview, .. } => doc
                    .operations
                    .iter()
                    .filter(|op| !op.kind.is_guide())
                    .zip(&preview.operations)
                    .filter(|(_, parsed)| !parsed.paths.is_empty())
                    .flat_map(|(op, parsed)| {
                        let colour = colours
                            .iter()
                            .find(|(id, _)| *id == op.id)
                            .map(|(_, colour)| *colour)
                            .unwrap_or(egui::Color32::WHITE);
                        parsed
                            .paths
                            .iter()
                            .filter(|path| path.points.len() >= 2)
                            .map(move |path| stencilcraft_ui_egui::GcodePreviewPath {
                                colour,
                                points: path
                                    .points
                                    .iter()
                                    .map(|point| stencilcraft_geom::Point::new(point.x, point.y))
                                    .collect(),
                                closed: path.closed,
                                width_mm,
                            })
                    })
                    .collect(),
                GcodePreviewState::Pending | GcodePreviewState::Error(_) => Vec::new(),
            };
            #[cfg(test)]
            {
                self.overlay_builds += 1;
            }
            self.overlay = Some(CachedOverlay {
                colours: colours.to_vec(),
                width_mm,
                paths: built,
            });
        }
        self.overlay
            .as_ref()
            .map(|cached| cached.paths.as_slice())
            .unwrap_or(&[])
    }
}

/// One legend row: the document operation's name, the emission label, and the parsed result.
#[derive(Clone, Debug)]
pub struct GcodeLegendRow {
    pub name: String,
    pub label: String,
    pub status: String,
    pub power: Option<u32>,
    pub feed: Option<f64>,
    pub passes: Option<u32>,
    pub colour: egui::Color32,
}

/// Pair each parsed operation with the document operation that produced it, in emission
/// order. Guides are never emitted, so they are filtered out on both sides.
pub fn legend_rows(
    doc: &Document,
    preview: &Preview,
    colour: impl Fn(&Operation) -> egui::Color32,
) -> Vec<GcodeLegendRow> {
    doc.operations
        .iter()
        .filter(|op| !op.kind.is_guide())
        .zip(&preview.operations)
        .map(|(op, parsed)| GcodeLegendRow {
            name: op.name.clone(),
            label: crate::operations::emission_label(op.kind),
            status: status_text(&parsed.status),
            power: parsed.power,
            feed: parsed.feed,
            passes: parsed.passes,
            colour: colour(op),
        })
        .collect()
}

/// The program's moves with their 1-based line numbers: `G0`/`G1` and the `M3`/`M4`/`M5`
/// that switch the beam, so the list reads like the file a machine receives.
fn program_lines(text: &str) -> Vec<(usize, String)> {
    text.lines()
        .enumerate()
        .filter_map(|(index, line)| {
            let code = line.trim();
            let move_or_beam = code.starts_with("G0 ")
                || code.starts_with("G1 ")
                || code.starts_with("M3")
                || code.starts_with("M4")
                || code.starts_with("M5");
            move_or_beam.then(|| (index + 1, line.to_string()))
        })
        .collect()
}

/// How many moves the program contains (the line list's rows).
pub fn program_moves(text: &str) -> usize {
    program_lines(text).len()
}

fn status_text(status: &PreviewStatus) -> String {
    match status {
        PreviewStatus::Emitted => i18n::t("emitted"),
        PreviewStatus::Empty(reason) => format!("{}: {reason}", i18n::t("empty")),
        PreviewStatus::Skipped(reason) => format!("{}: {reason}", i18n::t("skipped")),
    }
}

/// The stroke width the preview draws for a document, in millimetres: the kerf when the
/// document sets one, else the hairline a focused beam actually burns.
pub fn preview_line_width_mm(kerf_mm: f64) -> f32 {
    if kerf_mm > 0.0 { kerf_mm as f32 } else { 0.1 }
}

impl StencilApp {
    pub fn gcode_preview_panel(&mut self, ui: &mut egui::Ui) {
        let now = ui.input(|input| input.time);
        self.refresh_gcode_preview(now);
        if self.gcode_preview_cache.is_pending() {
            ui.ctx()
                .request_repaint_after(std::time::Duration::from_millis(150));
        }
        let mut dim = self.prefs.gcode_preview_dim;
        let response = ui.add(egui::Slider::new(&mut dim, 0.0..=0.7).text(i18n::t("Canvas dim")));
        if response.changed() {
            self.prefs.gcode_preview_dim = dim;
        }
        if response.drag_stopped() || (response.changed() && !response.dragged()) {
            self.save_prefs();
        }
        match self.gcode_preview_cache.state() {
            GcodePreviewState::Pending => {
                let _ = Text::new(i18n::t("Preview updating…"))
                    .role(TypeRole::Label)
                    .show(ui);
            }
            GcodePreviewState::Error(error) => {
                let _ = Text::new(i18n::t("G-code preview error"))
                    .role(TypeRole::Label)
                    .show(ui);
                let _ = Text::new(error.clone()).show(ui);
            }
            GcodePreviewState::Ready { report, preview } => {
                let rows = legend_rows(&self.engine.doc, preview, |op| self.operation_colour(op));
                let paths: usize = preview.operations.iter().map(|op| op.paths.len()).sum();
                let _ = Text::new(format!("{} operations · {paths} paths", rows.len()))
                    .role(TypeRole::Label)
                    .show(ui);
                let hint = if paths == 0 {
                    "No emitted paths."
                } else {
                    "The dimmed canvas marks the emitted cut paths."
                };
                let _ = Text::new(i18n::t(hint)).show(ui);
                for row in &rows {
                    draw_legend_row(ui, row);
                }
                if !report.warnings.is_empty() {
                    let _ = Text::new(i18n::t("Warnings"))
                        .role(TypeRole::Label)
                        .show(ui);
                    for warning in &report.warnings {
                        let _ = Text::new(warning.clone()).show(ui);
                    }
                }
                let lines = program_lines(&report.text);
                egui::CollapsingHeader::new(i18n::t("G-code lines"))
                    .id_salt("gcode-preview-lines")
                    .default_open(report.warnings.is_empty())
                    .show(ui, |ui| {
                        egui::ScrollArea::vertical()
                            .max_height(ui.available_height().max(120.0))
                            .auto_shrink([false, false])
                            .show(ui, |ui| {
                                for (number, line) in &lines {
                                    let _ = Text::new(format!("{number:>5}  {line}")).show(ui);
                                }
                            });
                    });
            }
        }
    }

    pub(crate) fn refresh_gcode_preview(&mut self, now: f64) {
        let settings = crate::desktop_gcode_settings();
        self.gcode_preview_cache.refresh(
            self.engine.instance_id(),
            self.engine.revision(),
            &settings,
            &self.engine.doc,
            now,
        );
    }

    /// The emitted paths, matched to their document operation's colour, in millimetres.
    pub fn gcode_preview_overlay(
        &mut self,
        doc: &Document,
    ) -> &[stencilcraft_ui_egui::GcodePreviewPath] {
        let colours: Vec<(u64, egui::Color32)> = doc
            .operations
            .iter()
            .filter(|op| !op.kind.is_guide())
            .map(|op| (op.id, self.operation_colour(op)))
            .collect();
        let width_mm = preview_line_width_mm(doc.kerf.width_mm);
        self.gcode_preview_cache.overlay(doc, &colours, width_mm)
    }
}

fn draw_legend_row(ui: &mut egui::Ui, row: &GcodeLegendRow) {
    ui.horizontal(|ui| {
        let (rect, _) = ui.allocate_exact_size(egui::vec2(12.0, 12.0), egui::Sense::hover());
        ui.painter().rect_filled(rect, 2.0, row.colour);
        let _ = Text::new(format!("{} · {}", row.name, row.label))
            .role(TypeRole::Label)
            .show(ui);
    });
    let _ = Text::new(row.status.clone()).show(ui);
    let settings = settings_text(row.power, row.feed, row.passes);
    if !settings.is_empty() {
        let _ = Text::new(settings).show(ui);
    }
}

fn settings_text(power: Option<u32>, feed: Option<f64>, passes: Option<u32>) -> String {
    let mut parts = Vec::new();
    if let Some(power) = power {
        parts.push(format!("{} {power}", i18n::t("power")));
    }
    if let Some(feed) = feed {
        parts.push(format!("{} {feed:.0} mm/min", i18n::t("feed")));
    }
    if let Some(passes) = passes {
        parts.push(format!("{} {passes}", i18n::t("passes")));
    }
    parts.join(" · ")
}

#[cfg(test)]
mod tests {
    use super::*;
    use stencilcraft_doc::OperationKind;
    use stencilcraft_gcode::preview::{OperationPreview, PreviewPath, PreviewPoint};

    fn laser_and_score() -> Document {
        let mut doc = Document::default();
        doc.operations.push(Operation {
            id: 1,
            name: "cut".to_string(),
            kind: OperationKind::Cut,
            settings: Default::default(),
            color: None,
            visible: true,
            locked: false,
            members: Vec::new(),
            icon: None,
        });
        doc.operations.push(Operation {
            id: 2,
            name: "score".to_string(),
            kind: OperationKind::Score,
            settings: Default::default(),
            color: None,
            visible: true,
            locked: false,
            members: Vec::new(),
            icon: None,
        });
        doc
    }

    fn preview() -> Preview {
        Preview {
            operations: vec![
                OperationPreview {
                    name: "cut".to_string(),
                    kind: "Cut".to_string(),
                    status: PreviewStatus::Emitted,
                    power: Some(500),
                    feed: Some(1000.0),
                    passes: Some(1),
                    paths: vec![PreviewPath {
                        points: vec![
                            PreviewPoint { x: 0.0, y: 0.0 },
                            PreviewPoint { x: 10.0, y: 0.0 },
                        ],
                        closed: false,
                    }],
                },
                OperationPreview {
                    name: "score".to_string(),
                    kind: "Score".to_string(),
                    status: PreviewStatus::Skipped("no driver".to_string()),
                    power: None,
                    feed: None,
                    passes: None,
                    paths: Vec::new(),
                },
            ],
        }
    }

    #[test]
    fn cache_computes_once_per_key_after_the_debounce() {
        let doc = Document::default();
        let settings = GcodeSettings::default();
        let mut cache = GcodePreviewCache::default();
        cache.refresh(1, 1, &settings, &doc, 0.0);
        assert!(matches!(cache.state(), GcodePreviewState::Pending));
        cache.refresh(1, 1, &settings, &doc, 0.1);
        assert!(matches!(cache.state(), GcodePreviewState::Pending));
        assert_eq!(cache.computations, 0, "the debounce has not elapsed");
        cache.refresh(1, 1, &settings, &doc, 0.2);
        assert!(matches!(cache.state(), GcodePreviewState::Ready { .. }));
        assert_eq!(cache.computations, 1);

        cache.refresh(1, 1, &settings, &doc, 5.0);
        assert_eq!(cache.computations, 1, "the same key does not recompute");

        cache.refresh(1, 2, &settings, &doc, 5.0);
        assert!(matches!(cache.state(), GcodePreviewState::Pending));
        assert_eq!(cache.computations, 1);
        cache.refresh(1, 2, &settings, &doc, 5.2);
        assert!(matches!(cache.state(), GcodePreviewState::Ready { .. }));
        assert_eq!(cache.computations, 2, "the changed revision recomputes");
    }

    #[test]
    fn cache_recomputes_when_another_document_has_the_same_revision() {
        let settings = GcodeSettings::default();
        let doc = laser_and_score();
        let mut cache = GcodePreviewCache::default();
        cache.refresh(1, 0, &settings, &doc, 0.0);
        cache.refresh(1, 0, &settings, &doc, 0.2);
        assert_eq!(cache.computations, 1);
        cache.refresh(2, 0, &settings, &doc, 1.0);
        assert!(cache.is_pending());
        cache.refresh(2, 0, &settings, &doc, 1.2);
        assert_eq!(cache.computations, 2);
    }

    #[test]
    fn cache_keeps_an_export_error_instead_of_an_empty_success() {
        let doc = Document::default();
        let settings = GcodeSettings {
            feed_mm_per_min: 0.0,
            ..GcodeSettings::default()
        };
        let mut cache = GcodePreviewCache::default();
        cache.refresh(1, 1, &settings, &doc, 0.0);
        cache.refresh(1, 1, &settings, &doc, 0.2);
        assert!(matches!(cache.state(), GcodePreviewState::Error(_)));
    }

    #[test]
    fn starter_document_produces_paths_for_every_operation() {
        let path = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../examples/starter.stencilcraft"
        );
        let doc = stencilcraft_doc::load_from(path).expect("starter document");
        let settings = GcodeSettings::default();
        let mut cache = GcodePreviewCache::default();
        cache.refresh(1, 0, &settings, &doc, 0.0);
        cache.refresh(1, 0, &settings, &doc, 0.2);
        let (_, preview) = cache.ready().expect("the starter document previews");
        let emitted = doc
            .operations
            .iter()
            .filter(|op| !op.kind.is_guide())
            .count();
        assert_eq!(preview.operations.len(), emitted);
        assert!(
            preview.operations.iter().all(|op| !op.paths.is_empty()),
            "every starter operation emits at least one path: {:?}",
            preview.operations
        );
    }

    #[test]
    fn legend_uses_the_emission_label_and_separates_status() {
        let rows = legend_rows(&laser_and_score(), &preview(), |_| egui::Color32::WHITE);
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].name, "cut");
        assert_eq!(rows[0].label, "Laser (Line)");
        assert!(!rows[0].label.contains("emitted"));
        assert_eq!(rows[1].name, "score");
        assert_eq!(rows[1].label, "Score");
        assert!(rows[1].status.starts_with("skipped"));
        assert!(!rows[1].label.contains("skipped"));
        assert_eq!(rows[0].power, Some(500));
        assert_eq!(rows[0].passes, Some(1));
    }

    #[test]
    fn the_overlay_is_built_once_and_reused_between_frames() {
        let path = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../examples/starter.stencilcraft"
        );
        let doc = stencilcraft_doc::load_from(path).expect("starter document");
        let settings = GcodeSettings::default();
        let mut cache = GcodePreviewCache::default();
        cache.refresh(0, &settings, &doc, 0.0);
        cache.refresh(0, &settings, &doc, 0.2);
        let colours: Vec<(u64, egui::Color32)> = doc
            .operations
            .iter()
            .map(|op| (op.id, egui::Color32::WHITE))
            .collect();

        let first = cache.overlay(&doc, &colours, 0.1).len();
        assert!(first > 0, "the starter document paints paths");
        let builds = cache.overlay_builds;
        let second = cache.overlay(&doc, &colours, 0.1).len();
        assert_eq!(second, first);
        assert_eq!(
            cache.overlay_builds, builds,
            "an unchanged frame reuses the cached overlay"
        );

        cache.overlay(&doc, &colours, 0.3);
        assert_eq!(
            cache.overlay_builds,
            builds + 1,
            "a changed line width rebuilds the overlay"
        );
    }

    #[test]
    fn the_stroke_width_is_the_document_line_width() {
        assert_eq!(
            preview_line_width_mm(0.3),
            0.3,
            "a set kerf is the line width"
        );
        assert!(
            (0.0..0.2).contains(&preview_line_width_mm(0.0)),
            "an unset kerf falls back to a hairline below the default 0.2 mm fill step"
        );
    }
}
