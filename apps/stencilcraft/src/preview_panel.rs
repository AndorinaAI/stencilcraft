//! Live G-code preview: a cached parse of the text the desktop would export, a legend
//! whose labels match the Operations row, and the overlay paths the canvas paints.

use craft_theme::TypeRole;
use craft_ui::buttons::Button;
use craft_ui::contract::{
    Bind, Props as _, SelectMode, Show as _, ShowCollection as _, ShowContainer as _,
};
use craft_ui::display::Text;
use craft_ui::layout_components::Row;
use craft_ui::list::{List, ListRow};
use craft_ui::value_drag::Slider;
use eframe::egui;
use std::sync::Arc;
use std::sync::atomic::{AtomicU8, AtomicU64, Ordering};
use std::sync::mpsc;
use stencilcraft_doc::{Document, Operation};
use stencilcraft_gcode::preview::{Preview, PreviewStatus};
use stencilcraft_gcode::{ExportWatch, GcodeReport, GcodeSettings};

use crate::{StencilApp, i18n};

/// How long a changed document waits before the preview is recomputed, in seconds.
const DEBOUNCE_SECONDS: f64 = 0.15;

/// The worker's stage: writing the program.
const STAGE_EXPORT: u8 = 0;
/// The worker's stage: parsing the program into the preview.
const STAGE_PARSE: u8 = 1;

#[derive(Clone, PartialEq)]
struct PreviewKey {
    /// The engine instance: two documents can share a revision (both fresh ones are `0`).
    instance: u64,
    revision: u64,
    settings: GcodeSettings,
}

/// The cached preview state: updating, running off the UI thread, ready, cancelled, or the
/// export/parse error to show instead.
#[derive(Default)]
pub enum GcodePreviewState {
    /// A changed document is waiting out the debounce.
    #[default]
    Pending,
    /// A background job is writing and parsing the program.
    Running {
        /// egui frame time when the job started, seconds; `None` until the first frame after
        /// a menu action started it without one.
        started: Option<f64>,
    },
    /// The emitted program and its parsed preview.
    Ready {
        report: GcodeReport,
        preview: Preview,
    },
    /// The export or the parse failed; the overlay stays empty.
    Error(String),
    /// The person stopped the job; the preview keeps nothing from it.
    Cancelled,
}

/// What one background job returns when it finishes.
enum JobOutcome {
    Ready {
        report: GcodeReport,
        preview: Preview,
    },
    Error(String),
    Cancelled,
}

/// One preview computation running off the UI thread.
struct PreviewJob {
    cancel: Arc<std::sync::atomic::AtomicBool>,
    strokes: Arc<AtomicU64>,
    stage: Arc<AtomicU8>,
    rx: mpsc::Receiver<JobOutcome>,
    started: Option<f64>,
}

/// The overlay built for one preview: the operation colours and line width it was drawn
/// with, so a colour or kerf change rebuilds it and an unchanged frame reuses it.
struct CachedOverlay {
    colours: Vec<(u64, egui::Color32)>,
    width_mm: f32,
    paths: Vec<stencilcraft_ui_egui::GcodePreviewPath>,
    /// Raster operations' burned bitmaps, one textured quad per placed image.
    rasters: Vec<stencilcraft_ui_egui::GcodeRasterQuad>,
    /// Keeps the uploaded bitmaps alive while the overlay refers to them.
    _textures: Vec<egui::TextureHandle>,
}

/// The widest a raster preview bitmap may be: 2048² is 16 MB of RGBA. A finer scan is
/// sampled down to this and still shows the grid, instead of exhausting memory.
const MAX_RASTER_SIDE: usize = 2048;

/// Lines per index chunk: the panel finds any row by scanning at most this many lines.
const LINE_CHUNK: usize = 256;

/// A chunked index into the emitted program, so the line list formats only the rows in
/// view instead of building a String for each of millions.
pub struct GcodeLineIndex {
    revision: u64,
    #[cfg(test)]
    key_reads: std::cell::Cell<usize>,
    starts: Vec<usize>,
    total: usize,
}

// A line number is its own key. The Craft list asks for rows in view only.
impl craft_behavior::DisplayOrder<usize> for GcodeLineIndex {
    fn len(&self) -> usize {
        self.len()
    }

    fn revision(&self) -> Option<u64> {
        Some(self.revision)
    }

    fn key(&self, at: usize) -> usize {
        #[cfg(test)]
        self.key_reads.set(self.key_reads.get() + 1);
        at
    }

    fn index_of(&self, key: &usize) -> Option<usize> {
        (*key < self.len()).then_some(*key)
    }
}

impl craft_behavior::ItemSource<usize> for GcodeLineIndex {
    // The keys are unique and looked up in constant time. This lets Craft
    // restore measured heights without visiting every line on each frame.
    fn indexed_auto_rows(&self) -> bool {
        true
    }
}

impl GcodeLineIndex {
    fn build(text: &str) -> Self {
        let mut starts = vec![0];
        let mut total = 0usize;
        for (at, byte) in text.as_bytes().iter().enumerate() {
            if *byte != b'\n' {
                continue;
            }
            total += 1;
            if total.is_multiple_of(LINE_CHUNK) && at + 1 < text.len() {
                starts.push(at + 1);
            }
        }
        if !text.is_empty() && !text.ends_with('\n') {
            total += 1;
        }
        static NEXT_REVISION: AtomicU64 = AtomicU64::new(1);
        Self {
            starts,
            total,
            revision: NEXT_REVISION.fetch_add(1, Ordering::Relaxed),
            #[cfg(test)]
            key_reads: std::cell::Cell::default(),
        }
    }

    fn show_lines(&self, ui: &mut egui::Ui, text: &str) {
        // A scrolling dock can offer infinite height. Bound the list's own
        // viewport so Craft only measures visible rows, even in that dock.
        let _ = List::new(i18n::t("G-code lines"))
            .id_salt("gcode-preview-rows")
            .select(SelectMode::None)
            .max_rows(32)
            .show_items(ui, self, &mut |row, _| {
                let line = self.line(text, *row).unwrap_or_default();
                ListRow::new(format!("{:>5}  {line}", row + 1))
            });
    }

    /// The number of lines in the indexed program.
    pub fn len(&self) -> usize {
        self.total
    }

    /// Whether the program has no lines at all.
    pub fn is_empty(&self) -> bool {
        self.total == 0
    }

    /// Line `row`, 0-based, or `None` past the end.
    pub fn line<'a>(&self, text: &'a str, row: usize) -> Option<&'a str> {
        let start = *self.starts.get(row / LINE_CHUNK)?;
        text.get(start..)?.lines().nth(row % LINE_CHUNK)
    }
}

/// The desktop's preview cache. It recomputes only when `(instance, revision, settings)` changes and
/// the debounce has elapsed, never once per frame. The painted overlay is cached beside it.
#[derive(Default)]
pub struct GcodePreviewCache {
    key: Option<PreviewKey>,
    state: GcodePreviewState,
    pending_since: Option<f64>,
    job: Option<PreviewJob>,
    overlay: Option<CachedOverlay>,
    line_index: Option<GcodeLineIndex>,
    #[cfg(test)]
    computations: u32,
    #[cfg(test)]
    overlay_builds: u32,
    /// A test gate the worker waits on before computing, so a test can watch a running job
    /// and cancel it without racing a fast one.
    #[cfg(test)]
    pub(crate) hold_job: Option<mpsc::Receiver<()>>,
}

impl GcodePreviewCache {
    /// Note the document's current key, poll a running job, and, when the key is new, wait
    /// out the debounce before starting one. `now` is egui's frame time in seconds.
    pub fn refresh(
        &mut self,
        instance: u64,
        revision: u64,
        settings: &GcodeSettings,
        doc: &Document,
        now: f64,
    ) {
        self.poll(now);
        let key = PreviewKey {
            instance,
            revision,
            settings: settings.clone(),
        };
        if self.key.as_ref() != Some(&key) {
            self.abandon();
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
            self.start(doc, settings, Some(now));
        }
    }

    /// Take a finished job's outcome, if there is one.
    fn poll(&mut self, now: f64) {
        let first_frame = self.job.as_ref().is_some_and(|job| job.started.is_none());
        if first_frame {
            if let Some(job) = self.job.as_mut() {
                job.started = Some(now);
            }
            if let GcodePreviewState::Running { started } = &mut self.state {
                *started = Some(now);
            }
        }
        let Some(job) = self.job.as_ref() else {
            return;
        };
        let outcome = match job.rx.try_recv() {
            Ok(outcome) => outcome,
            Err(mpsc::TryRecvError::Empty) => return,
            Err(mpsc::TryRecvError::Disconnected) => {
                JobOutcome::Error("the preview worker stopped".to_string())
            }
        };
        self.job = None;
        self.pending_since = None;
        self.line_index = None;
        // The painted overlay was built while the job was still running (empty); the
        // landed program replaces it on the next frame.
        self.overlay = None;
        self.state = match outcome {
            JobOutcome::Ready { report, preview } => {
                self.line_index = Some(GcodeLineIndex::build(&report.text));
                GcodePreviewState::Ready { report, preview }
            }
            JobOutcome::Error(error) => GcodePreviewState::Error(error),
            JobOutcome::Cancelled => GcodePreviewState::Cancelled,
        };
    }

    fn start(&mut self, doc: &Document, settings: &GcodeSettings, now: Option<f64>) {
        self.abandon();
        self.pending_since = None;
        self.overlay = None;
        self.line_index = None;
        #[cfg(test)]
        {
            self.computations += 1;
        }
        let watch = ExportWatch::new();
        let stage = Arc::new(AtomicU8::new(STAGE_EXPORT));
        #[cfg(test)]
        let gate = self.hold_job.take();
        #[cfg(not(test))]
        let gate = None;
        let job = PreviewJob {
            cancel: watch.cancel.clone(),
            strokes: watch.strokes.clone(),
            stage: stage.clone(),
            rx: spawn_preview_job(doc.clone(), settings.clone(), watch, stage, gate),
            started: now,
        };
        self.state = GcodePreviewState::Running { started: now };
        self.job = Some(job);
    }

    /// Forget the running job: its result will be dropped, and it stops between strokes.
    fn abandon(&mut self) {
        if let Some(job) = self.job.take() {
            job.cancel.store(true, Ordering::Relaxed);
        }
    }

    /// Stop a running job at the person's request.
    pub fn cancel(&mut self) {
        self.abandon();
        self.pending_since = None;
        self.line_index = None;
        self.state = GcodePreviewState::Cancelled;
    }

    /// Recompute now, skipping the debounce: a menu action wants the program at once.
    pub fn refresh_now(
        &mut self,
        instance: u64,
        revision: u64,
        settings: &GcodeSettings,
        doc: &Document,
    ) {
        self.key = Some(PreviewKey {
            instance,
            revision,
            settings: settings.clone(),
        });
        self.start(doc, settings, None);
    }

    pub fn state(&self) -> &GcodePreviewState {
        &self.state
    }

    /// Whether a changed key is waiting out the debounce or a job is still running.
    pub fn is_pending(&self) -> bool {
        matches!(
            self.state,
            GcodePreviewState::Pending | GcodePreviewState::Running { .. }
        )
    }

    /// Seconds the running job has taken, for its progress line.
    pub fn elapsed(&self, now: f64) -> f64 {
        match self.state {
            GcodePreviewState::Running {
                started: Some(start),
            } => (now - start).max(0.0),
            _ => 0.0,
        }
    }

    /// Strokes the running job has written so far.
    pub fn strokes(&self) -> u64 {
        self.job
            .as_ref()
            .map(|job| job.strokes.load(Ordering::Relaxed))
            .unwrap_or(0)
    }

    /// Which phase the running job is in.
    pub fn stage(&self) -> u8 {
        self.job
            .as_ref()
            .map(|job| job.stage.load(Ordering::Relaxed))
            .unwrap_or(STAGE_EXPORT)
    }

    /// Test-only: block until a started job lands, polling the way a frame would.
    /// Call only once the debounce has elapsed and the job has started.
    #[cfg(test)]
    pub(crate) fn settle(&mut self) {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(120);
        while self.job.is_some() && std::time::Instant::now() < deadline {
            std::thread::sleep(std::time::Duration::from_millis(2));
            self.poll(0.0);
        }
    }

    #[cfg(test)]
    fn ready(&self) -> Option<(&GcodeReport, &Preview)> {
        match &self.state {
            GcodePreviewState::Ready { report, preview } => Some((report, preview)),
            GcodePreviewState::Pending
            | GcodePreviewState::Running { .. }
            | GcodePreviewState::Error(_)
            | GcodePreviewState::Cancelled => None,
        }
    }

    /// The painted overlay, rebuilt only when the parsed preview, the operation colours or
    /// the line width changed. One `Vec` per emitted path lives here instead of one per frame.
    fn overlay(
        &mut self,
        doc: &Document,
        colours: &[(u64, egui::Color32)],
        width_mm: f32,
        ctx: &egui::Context,
    ) -> (
        &[stencilcraft_ui_egui::GcodePreviewPath],
        &[stencilcraft_ui_egui::GcodeRasterQuad],
    ) {
        if self
            .overlay
            .as_ref()
            .is_none_or(|cached| cached.colours != colours || cached.width_mm != width_mm)
        {
            let mut paths = Vec::new();
            let mut rasters = Vec::new();
            let mut textures = Vec::new();
            if let GcodePreviewState::Ready { preview, .. } = &self.state {
                for (op, parsed) in doc
                    .operations
                    .iter()
                    .filter(|op| !op.kind.is_guide())
                    .zip(&preview.operations)
                {
                    let colour = colours
                        .iter()
                        .find(|(id, _)| *id == op.id)
                        .map(|(_, colour)| *colour)
                        .unwrap_or(egui::Color32::WHITE);
                    // A Raster operation over images becomes one tinted bitmap of the burned
                    // grid: the machine's real scan, drawn as a single textured quad instead
                    // of hundreds of thousands of line shapes per frame. Shape members are
                    // rasterized in the encoder, so an operation holding any of them draws
                    // its parsed scan lines instead.
                    let images_only = op
                        .members
                        .iter()
                        .all(|member| doc.get_image(*member).is_some());
                    if op.effective_strategy() == stencilcraft_doc::Strategy::Raster && images_only
                    {
                        for member in &op.members {
                            let Some(image) = doc.get_image(*member) else {
                                continue;
                            };
                            if parsed.paths.is_empty() {
                                continue;
                            }
                            let bitmap = raster_bitmap(image, &parsed.paths, colour);
                            let texture = ctx.load_texture(
                                format!("gcode-raster-{}-{}", op.id, image.id),
                                bitmap,
                                egui::TextureOptions::NEAREST,
                            );
                            rasters.push(stencilcraft_ui_egui::GcodeRasterQuad {
                                texture: texture.id(),
                                corners: burn_corners(image),
                            });
                            textures.push(texture);
                        }
                        continue;
                    }
                    paths.extend(
                        parsed
                            .paths
                            .iter()
                            .filter(|path| path.points.len() >= 2)
                            .map(|path| stencilcraft_ui_egui::GcodePreviewPath {
                                colour,
                                points: path
                                    .points
                                    .iter()
                                    .map(|point| stencilcraft_geom::Point::new(point.x, point.y))
                                    .collect(),
                                closed: path.closed,
                                width_mm,
                            }),
                    );
                }
            }
            #[cfg(test)]
            {
                self.overlay_builds += 1;
            }
            self.overlay = Some(CachedOverlay {
                colours: colours.to_vec(),
                width_mm,
                paths,
                rasters,
                _textures: textures,
            });
        }
        self.overlay
            .as_ref()
            .map(|cached| (cached.paths.as_slice(), cached.rasters.as_slice()))
            .unwrap_or((&[], &[]))
    }

    /// The report text and its chunked line index, once a job is ready.
    pub fn lines(&self) -> Option<(&str, &GcodeLineIndex)> {
        match &self.state {
            GcodePreviewState::Ready { report, .. } => self
                .line_index
                .as_ref()
                .map(|index| (report.text.as_str(), index)),
            _ => None,
        }
    }
}

/// Run one preview computation and hand its outcome back through the channel. On native
/// targets it runs on its own thread so the frame that starts it returns at once; wasm has no
/// threads, so it runs inline there.
fn spawn_preview_job(
    doc: Document,
    settings: GcodeSettings,
    watch: ExportWatch,
    stage: Arc<AtomicU8>,
    gate: Option<mpsc::Receiver<()>>,
) -> mpsc::Receiver<JobOutcome> {
    let (tx, rx) = mpsc::channel();
    let job = move || {
        if let Some(gate) = gate {
            let _ = gate.recv();
        }
        let _ = tx.send(run_preview_job(&doc, &settings, &watch, &stage));
    };
    #[cfg(not(target_arch = "wasm32"))]
    std::thread::spawn(job);
    #[cfg(target_arch = "wasm32")]
    job();
    rx
}

fn run_preview_job(
    doc: &Document,
    settings: &GcodeSettings,
    watch: &ExportWatch,
    stage: &AtomicU8,
) -> JobOutcome {
    let working = match stencilcraft_kerf::apply_for_export(doc, &Default::default()) {
        Ok(working) => working,
        Err(error) => return JobOutcome::Error(error.to_string()),
    };
    let report = match stencilcraft_gcode::export_report_watched(&working, settings, Some(watch)) {
        Ok(report) => report,
        Err(stencilcraft_gcode::GcodeError::Cancelled) => return JobOutcome::Cancelled,
        Err(error) => return JobOutcome::Error(error.to_string()),
    };
    if watch.cancel.load(Ordering::Relaxed) {
        return JobOutcome::Cancelled;
    }
    stage.store(STAGE_PARSE, Ordering::Relaxed);
    match stencilcraft_gcode::preview::parse_with_warnings(&report.text, &report.warnings) {
        Ok(preview) => JobOutcome::Ready { report, preview },
        Err(error) => JobOutcome::Error(format!("preview: {error}")),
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

/// How many moves the program contains (the line list's rows), counted without building
/// a String per line: a dense raster program has millions.
pub fn program_moves(text: &str) -> usize {
    text.lines()
        .filter(|line| {
            let code = line.trim();
            code.starts_with("G0 ")
                || code.starts_with("G1 ")
                || code.starts_with("M3")
                || code.starts_with("M4")
                || code.starts_with("M5")
        })
        .count()
}

/// The axis-aligned rectangle a burn covers for `image`: its own placement when upright, or
/// its turned bounds when turned (the encoder resamples the turn into that rectangle).
fn burn_rect(image: &stencilcraft_doc::RasterImage) -> [f64; 4] {
    if image.rotation_deg == 0.0 {
        [image.x_mm, image.y_mm, image.width_mm, image.height_mm]
    } else {
        let bounds = image.bounds();
        [bounds.x0, bounds.y0, bounds.width(), bounds.height()]
    }
}

/// The corners of [`burn_rect`], clockwise from the top left.
fn burn_corners(image: &stencilcraft_doc::RasterImage) -> [stencilcraft_geom::Point; 4] {
    let [x, y, w, h] = burn_rect(image);
    [
        stencilcraft_geom::Point::new(x, y),
        stencilcraft_geom::Point::new(x + w, y),
        stencilcraft_geom::Point::new(x + w, y + h),
        stencilcraft_geom::Point::new(x, y + h),
    ]
}

/// The burned scan grid of one image, tinted with its operation's colour, at the image's
/// native resolution (sampled down past [`MAX_RASTER_SIDE`]). Built from the parsed G-code
/// runs, so the alternating direction and the real power cells are what the machine runs.
fn raster_bitmap(
    image: &stencilcraft_doc::RasterImage,
    paths: &[stencilcraft_gcode::preview::PreviewPath],
    colour: egui::Color32,
) -> egui::ColorImage {
    if image.width_px == 0
        || image.height_px == 0
        || image.width_mm <= 0.0
        || image.height_mm <= 0.0
    {
        return egui::ColorImage::filled([1, 1], egui::Color32::TRANSPARENT);
    }
    let [x_mm, y_mm, width_mm, height_mm] = burn_rect(image);
    let w = ((width_mm * f64::from(image.width_px) / image.width_mm).round() as usize).max(1);
    let h = ((height_mm * f64::from(image.height_px) / image.height_mm).round() as usize).max(1);
    let scale = (MAX_RASTER_SIDE as f64 / w.max(h) as f64).min(1.0);
    let tw = ((w as f64 * scale).round() as usize).max(1);
    let th = ((h as f64 * scale).round() as usize).max(1);
    let mut bitmap = egui::ColorImage::filled([tw, th], egui::Color32::TRANSPARENT);
    let to_px = |point: &stencilcraft_gcode::preview::PreviewPoint| {
        let fx = (point.x - x_mm) / width_mm;
        // Texture rows run top-down; document Y runs bottom-up.
        let fy = (y_mm + height_mm - point.y) / height_mm;
        (
            (fx * tw as f64).clamp(0.0, tw as f64 - 1.0) as i32,
            (fy * th as f64).clamp(0.0, th as f64 - 1.0) as i32,
        )
    };
    for path in paths {
        for pair in path.points.windows(2) {
            let (x0, y0) = to_px(&pair[0]);
            let (x1, y1) = to_px(&pair[1]);
            draw_pixel_line(&mut bitmap, x0, y0, x1, y1, colour);
        }
    }
    bitmap
}

/// One-pixel-wide line into a bitmap, stepping the longer axis so a shallow scan run stays
/// continuous at native resolution.
fn draw_pixel_line(
    image: &mut egui::ColorImage,
    x0: i32,
    y0: i32,
    x1: i32,
    y1: i32,
    colour: egui::Color32,
) {
    let [tw, th] = image.size;
    let steps = (x1 - x0).abs().max((y1 - y0).abs()).max(1);
    for step in 0..=steps {
        let x = x0 + ((x1 - x0) as i64 * step as i64 / steps as i64) as i32;
        let y = y0 + ((y1 - y0) as i64 * step as i64 / steps as i64) as i32;
        if x >= 0 && y >= 0 && (x as usize) < tw && (y as usize) < th {
            image.pixels[y as usize * tw + x as usize] = colour;
        }
    }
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
        let now = craft_ui::runtime::pointer::frame(ui.ctx()).time;
        self.refresh_gcode_preview(now);
        // Only the real app needs the repaint tick: a test harness has no wall clock to
        // wait on and would spin forever while a worker thread finishes.
        #[cfg(not(test))]
        if self.gcode_preview_cache.is_pending() {
            craft_ui::runtime::frame::request_repaint_after(ui.ctx(), 0.050);
        }
        let mut dim = f64::from(self.prefs.gcode_preview_dim);
        let label = i18n::t("Canvas dim");
        Text::new(label.clone()).role(TypeRole::Label).show(ui);
        let mut changed = false;
        Row::new().wrap(true).show(ui, |ui, _| {
            let edit = Slider::new(Bind::given(dim), 0.0..=0.7)
                .label(label.clone())
                .step(0.01)
                .show(ui);
            changed |= crate::apply_edit(&mut dim, &mut self.preview_dim_before, &edit.events);
            changed |= crate::panels::number_enabled(
                ui,
                "preview-dim-value",
                &label,
                &mut dim,
                0.0..=0.7,
                "{n}",
                true,
            );
        });
        if changed {
            self.prefs.gcode_preview_dim = dim as f32;
            if self.preview_dim_before.is_none() {
                self.save_prefs();
            }
        }
        let mut cancel_requested = false;
        let mut refresh_requested = false;
        match self.gcode_preview_cache.state() {
            GcodePreviewState::Pending => {
                let _ = Text::new(i18n::t("Preview updating…"))
                    .role(TypeRole::Label)
                    .show(ui);
            }
            GcodePreviewState::Running { .. } => {
                let elapsed = self.gcode_preview_cache.elapsed(now);
                let strokes = self.gcode_preview_cache.strokes();
                let stage = self.gcode_preview_cache.stage();
                Row::new().show(ui, |ui, _| {
                    craft_ui::display::Progress::indeterminate()
                        .label(i18n::t("Preview updating…"))
                        .show(ui);
                    if Button::new(i18n::t("Cancel")).show(ui).clicked() {
                        cancel_requested = true;
                    }
                });
                let doing = if stage >= STAGE_PARSE {
                    i18n::t("Reading the preview…")
                } else {
                    i18n::t("Generating G-code…")
                };
                let _ = Text::new(format!("{doing} {strokes} strokes · {elapsed:.1} s"))
                    .role(TypeRole::Label)
                    .show(ui);
            }
            GcodePreviewState::Cancelled => {
                let _ = Text::new(i18n::t("Preview cancelled"))
                    .role(TypeRole::Label)
                    .show(ui);
                if Button::new(i18n::t("Refresh preview")).show(ui).clicked() {
                    refresh_requested = true;
                }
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
                if let Some((text, index)) = self.gcode_preview_cache.lines()
                    && !index.is_empty()
                {
                    craft_ui::sections::Section::new(i18n::t("G-code lines"))
                        .id_salt("gcode-preview-lines")
                        .initially_open(report.warnings.is_empty())
                        .show(ui, |ui, _| {
                            index.show_lines(ui, text);
                        });
                }
            }
        }
        if cancel_requested {
            self.gcode_preview_cache.cancel();
        }
        if refresh_requested {
            self.refresh_gcode_preview_now();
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
        if self.dry_run_waiting && !self.gcode_preview_cache.is_pending() {
            self.dry_run_waiting = false;
            self.status = match self.gcode_preview_cache.state() {
                GcodePreviewState::Ready { report, .. } => format!(
                    "dry run: {} move(s), {} warning(s) — see the G-code preview",
                    program_moves(&report.text),
                    report.warnings.len()
                ),
                GcodePreviewState::Error(error) => format!("dry run: {error}"),
                GcodePreviewState::Cancelled => "dry run: cancelled".to_string(),
                _ => "dry run: preview updating".to_string(),
            };
        }
    }

    /// Start the preview now, skipping the debounce: a menu action wants it at once.
    pub(crate) fn refresh_gcode_preview_now(&mut self) {
        let instance = self.engine.instance_id();
        let revision = self.engine.revision();
        let settings = GcodeSettings::default();
        self.gcode_preview_cache
            .refresh_now(instance, revision, &settings, &self.engine.doc);
    }

    /// The emitted paths and raster bitmaps, matched to their operation's colour, in
    /// millimetres.
    pub fn gcode_preview_overlay(
        &mut self,
        doc: &Document,
        ctx: &egui::Context,
    ) -> (
        &[stencilcraft_ui_egui::GcodePreviewPath],
        &[stencilcraft_ui_egui::GcodeRasterQuad],
    ) {
        let colours: Vec<(u64, egui::Color32)> = doc
            .operations
            .iter()
            .filter(|op| !op.kind.is_guide())
            .map(|op| (op.id, self.operation_colour(op)))
            .collect();
        let width_mm = preview_line_width_mm(doc.kerf.width_mm);
        self.gcode_preview_cache
            .overlay(doc, &colours, width_mm, ctx)
    }
}

fn draw_legend_row(ui: &mut egui::Ui, row: &GcodeLegendRow) {
    Row::new().show(ui, |ui, _| {
        crate::panels::colour_sample(ui, row.colour);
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
    fn canvas_dim_accepts_a_precise_value_alongside_the_slider() {
        use egui::accesskit::Role;
        use egui_kittest::{Harness, kittest::Queryable as _};
        let mut h = Harness::builder()
            .with_size([320.0, 450.0])
            .with_context_setup(|ctx| crate::framework::install_headless(ctx).unwrap())
            .build_ui_state(|ui, app| app.gcode_preview_panel(ui), StencilApp::new(None));
        h.run_steps(6);
        h.get_by_role_and_label(Role::SpinButton, "Canvas dim")
            .set_value_accesskit(0.42);
        h.run_steps(4);
        assert_eq!(h.state().prefs.gcode_preview_dim, 0.42);
        let slider = h.get_by_role_and_label(Role::Slider, "Canvas dim");
        assert!(
            !slider.rect().intersects(
                h.get_by_role_and_label(Role::SpinButton, "Canvas dim")
                    .rect()
            )
        );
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
        cache.settle();
        assert!(matches!(cache.state(), GcodePreviewState::Ready { .. }));
        assert_eq!(cache.computations, 1);

        cache.refresh(1, 1, &settings, &doc, 5.0);
        assert_eq!(cache.computations, 1, "the same key does not recompute");

        cache.refresh(1, 2, &settings, &doc, 5.0);
        assert!(matches!(cache.state(), GcodePreviewState::Pending));
        assert_eq!(cache.computations, 1);
        cache.refresh(1, 2, &settings, &doc, 5.2);
        cache.settle();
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
    fn cancel_stops_a_running_job_and_leaves_the_preview_cancelled() {
        let doc = Document::default();
        let settings = GcodeSettings::default();
        let mut cache = GcodePreviewCache::default();
        // Hold the worker at its gate so the job is provably running when Cancel lands.
        let (release, gate) = mpsc::channel();
        cache.hold_job = Some(gate);
        cache.refresh(1, 0, &settings, &doc, 0.0);
        cache.refresh(1, 0, &settings, &doc, 0.2);
        assert!(
            matches!(cache.state(), GcodePreviewState::Running { .. }),
            "the job started after the debounce"
        );
        cache.cancel();
        assert!(matches!(cache.state(), GcodePreviewState::Cancelled));
        drop(release);
        cache.settle();
        assert!(
            matches!(cache.state(), GcodePreviewState::Cancelled),
            "the abandoned job's result never replaces the cancelled state"
        );
    }

    #[test]
    fn a_scrolling_panel_does_not_expand_to_the_entire_program() {
        use craft_ui::{contract::Scroll, layout_components::Stack};
        let text = "G1 X10 Y20 S300\n".repeat(2048);
        let index = GcodeLineIndex::build(&text);
        let lines = index.len();
        let mut h = egui_kittest::Harness::builder()
            .with_size([320.0, 450.0])
            .with_context_setup(|ctx| crate::framework::install_headless(ctx).unwrap())
            .build_ui_state(
                move |ui, frame: &mut (f32, usize)| {
                    index.key_reads.set(0);
                    Stack::new()
                        .fill()
                        .scroll(Scroll::vertical())
                        .show(ui, |ui, _| {
                            index.show_lines(ui, &text);
                            frame.0 = ui.min_rect().height();
                        });
                    frame.1 = index.key_reads.get();
                },
                (0.0, 0),
            );
        // Craft indexes all keys on a new revision. Repainting that same
        // program must reuse the index and only look up the visible rows.
        h.run_steps(3);
        let (height, reads) = *h.state();
        assert!(
            reads > 0 && reads < lines,
            "{reads} keys read for {lines} lines"
        );
        assert!(height > 0.0 && height < 2048.0, "list height {height}");
    }

    #[test]
    fn the_line_index_finds_every_line_including_across_chunks() {
        let text: String = (0..(LINE_CHUNK * 2 + 7))
            .map(|n| format!("G1 X{n} Y0 S100\n"))
            .collect();
        let index = GcodeLineIndex::build(&text);
        assert_eq!(index.len(), LINE_CHUNK * 2 + 7);
        for row in [
            0,
            1,
            LINE_CHUNK - 1,
            LINE_CHUNK,
            LINE_CHUNK * 2,
            index.len() - 1,
        ] {
            assert_eq!(
                index.line(&text, row),
                Some(format!("G1 X{row} Y0 S100").as_str()),
                "row {row}"
            );
        }
        assert_eq!(index.line(&text, index.len()), None);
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
        cache.settle();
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
        cache.settle();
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
        cache.refresh(1, 0, &settings, &doc, 0.0);
        cache.refresh(1, 0, &settings, &doc, 0.2);
        cache.settle();
        let colours: Vec<(u64, egui::Color32)> = doc
            .operations
            .iter()
            .map(|op| (op.id, egui::Color32::WHITE))
            .collect();

        let ctx = egui::Context::default();
        let first = cache.overlay(&doc, &colours, 0.1, &ctx).0.len();
        assert!(first > 0, "the starter document paints paths");
        let builds = cache.overlay_builds;
        let second = cache.overlay(&doc, &colours, 0.1, &ctx).0.len();
        assert_eq!(second, first);
        assert_eq!(
            cache.overlay_builds, builds,
            "an unchanged frame reuses the cached overlay"
        );

        cache.overlay(&doc, &colours, 0.3, &ctx);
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
