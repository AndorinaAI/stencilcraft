//! Live G-code preview: a cached parse of the text the desktop would export, a legend
//! whose labels match the Operations row, and the overlay paths the canvas paints.

use craft_behavior::IconId;
use craft_theme::variant::{Emphasis, Tone};
use craft_theme::{ControlSize, TypeRole, Variant};
use craft_ui::buttons::{Button, IconButton};
use craft_ui::choice::{Checkbox, Segmented};
use craft_ui::contract::{
    Bind, Entry, Gap, LabelScheme, Pad, Props as _, SelectMode, Show as _, ShowCollection as _,
    ShowContainer as _, Sizing,
};
use craft_ui::display::{Badge, BadgeShape, Divider, Elide, Progress, Shade, Text};
use craft_ui::form::{Field, FieldGroup, SliderField};
use craft_ui::layout_components::{Row, Stack};
use craft_ui::list::{List, ListRow};
use craft_ui::notices::{Notice, NoticeLayout};
use craft_ui::pickers::Select;
use craft_ui::sections::{FooterEdge, Panel, Section};
use craft_ui::style::SurfaceKind;
use craft_ui::value_drag::Slider;
use eframe::egui;
use std::sync::Arc;
use std::sync::atomic::{AtomicU8, AtomicU64, Ordering};
use std::sync::mpsc;
use stencilcraft_doc::{Document, Operation};
use stencilcraft_gcode::preview::{
    DEFAULT_RAPID_MM_PER_MIN, MoveKind, OperationStats, Preview, PreviewStats, PreviewStatus,
    PreviewTimeline,
};
use stencilcraft_gcode::{ExportWatch, GcodeReport, GcodeSettings};

use crate::{StencilApp, i18n};

/// Speed multiplier presets shown in the simulation controls.
pub const SIMULATION_SPEEDS: [f64; 5] = [1.0, 2.0, 5.0, 10.0, 50.0];

/// Upper bound on timeline moves sampled when building a live simulation overlay.
pub const MAX_SIMULATION_MOVES: usize = 12_000;

/// Exact 1:1 move radius kept around the active tool head during bounded sampling.
const SIM_ACTIVE_WINDOW: usize = 64;

/// Maximum delta time integrated per frame while playing so system pauses do not jump the head.
const MAX_SIM_DT_S: f64 = 0.25;

static EMPTY_SIM_OVERLAY: stencilcraft_ui_egui::GcodeSimulationOverlay =
    stencilcraft_ui_egui::GcodeSimulationOverlay {
        completed_cuts: Vec::new(),
        remaining_cuts: Vec::new(),
        travel_segments: Vec::new(),
        head: None,
    };

#[derive(Clone, Debug, PartialEq, Eq)]
struct SimOverlayKey {
    position_bits: Option<u64>,
    pass_filter: Option<u32>,
    show_travel: bool,
    rapid_bits: u64,
    width_bits: u32,
    colours: Vec<(u64, egui::Color32)>,
}

/// Self-contained playback, filter, and cache state for cut simulation.
/// Stored inside [`GcodePreviewCache`] (never on `StencilApp`) so the future Make
/// workspace can own and render it directly.
#[derive(Clone, Debug)]
pub struct CutSimulationState {
    pub playing: bool,
    /// `None` renders the complete static preview; `Some(t)` scrubs/plays at `t` seconds.
    pub position_s: Option<f64>,
    pub speed: f64,
    pub show_travel: bool,
    pub pass_filter: Option<u32>,
    pub rapid_mm_per_min: f64,
    last_tick: Option<f64>,
    cached_key: Option<(Option<u32>, u64)>,
    timeline: Option<PreviewTimeline>,
    op_spans: Vec<std::ops::Range<usize>>,
    stats: Option<PreviewStats>,
    cached_overlay: Option<(SimOverlayKey, stencilcraft_ui_egui::GcodeSimulationOverlay)>,
    #[cfg(test)]
    overlay_builds: u32,
}

impl Default for CutSimulationState {
    fn default() -> Self {
        Self {
            playing: false,
            position_s: None,
            speed: 1.0,
            show_travel: true,
            pass_filter: None,
            rapid_mm_per_min: DEFAULT_RAPID_MM_PER_MIN,
            last_tick: None,
            cached_key: None,
            timeline: None,
            op_spans: Vec::new(),
            stats: None,
            cached_overlay: None,
            #[cfg(test)]
            overlay_builds: 0,
        }
    }
}

impl CutSimulationState {
    /// Reset playback when a fresh preview lands, while keeping user preferences
    /// (`show_travel`, `speed`, `rapid_mm_per_min`).
    pub fn reset_for_new_preview(&mut self, max_pass: u32) {
        self.playing = false;
        self.position_s = None;
        self.last_tick = None;
        self.cached_key = None;
        self.timeline = None;
        self.op_spans.clear();
        self.stats = None;
        self.cached_overlay = None;
        if self.pass_filter.is_some_and(|p| p > max_pass || p == 0) {
            self.pass_filter = None;
        }
    }

    /// Return a cached simulation overlay, rebuilding only when playback time, pass filter,
    /// travel visibility, rapid speed, stroke width, or operation colours changed.
    pub fn simulation_overlay(
        &mut self,
        doc: &Document,
        preview: &Preview,
        colours: &[(u64, egui::Color32)],
        width_mm: f32,
    ) -> &stencilcraft_ui_egui::GcodeSimulationOverlay {
        let rapid = if self.rapid_mm_per_min.is_finite() && self.rapid_mm_per_min > 0.0 {
            self.rapid_mm_per_min
        } else {
            DEFAULT_RAPID_MM_PER_MIN
        };
        let key = SimOverlayKey {
            position_bits: self.position_s.map(f64::to_bits),
            pass_filter: self.pass_filter,
            show_travel: self.show_travel,
            rapid_bits: rapid.to_bits(),
            width_bits: width_mm.to_bits(),
            colours: colours.to_vec(),
        };
        if self
            .cached_overlay
            .as_ref()
            .is_none_or(|(cached_key, _)| *cached_key != key)
        {
            let built = build_simulation_overlay(doc, preview, self, colours, width_mm);
            #[cfg(test)]
            {
                self.overlay_builds += 1;
            }
            self.cached_overlay = Some((key, built));
        }
        match self.cached_overlay.as_ref() {
            Some((_, overlay)) => overlay,
            None => &EMPTY_SIM_OVERLAY,
        }
    }

    fn cache_key(&self) -> (Option<u32>, u64) {
        let rapid = if self.rapid_mm_per_min.is_finite() && self.rapid_mm_per_min > 0.0 {
            self.rapid_mm_per_min
        } else {
            DEFAULT_RAPID_MM_PER_MIN
        };
        (self.pass_filter, rapid.to_bits())
    }

    /// Ensure cached timeline and stats match the current `pass_filter` and `rapid_mm_per_min`.
    pub fn ensure_cached(&mut self, preview: &Preview) -> (&PreviewTimeline, &PreviewStats) {
        let key = self.cache_key();
        if self.cached_key != Some(key) || self.timeline.is_none() || self.stats.is_none() {
            let timeline = preview.timeline(self.pass_filter, self.rapid_mm_per_min);
            let op_spans = build_op_spans(&timeline, &preview.moves);
            let stats = preview.stats(self.pass_filter, self.rapid_mm_per_min);
            self.cached_key = Some(key);
            self.timeline = Some(timeline);
            self.op_spans = op_spans;
            self.stats = Some(stats);
        }
        // Both options are guaranteed populated immediately above; return safely without unwrap.
        let tl = self
            .timeline
            .get_or_insert_with(|| preview.timeline(self.pass_filter, self.rapid_mm_per_min));
        let st = self
            .stats
            .get_or_insert_with(|| preview.stats(self.pass_filter, self.rapid_mm_per_min));
        (tl, st)
    }

    /// Whether the canvas should draw the simulation overlay instead of the full static preview.
    pub fn is_scrubbing_or_filtered(&self) -> bool {
        self.position_s.is_some() || self.pass_filter.is_some()
    }

    /// Advance playback by the elapsed time since the previous frame. Returns whether playback
    /// is still active after this tick.
    pub fn advance(&mut self, preview: &Preview, now: f64) -> bool {
        if !self.playing {
            return false;
        }
        if !now.is_finite() {
            return self.playing;
        }
        let speed = if self.speed.is_finite() && self.speed > 0.0 {
            self.speed
        } else {
            1.0
        };
        let dt = self
            .last_tick
            .map_or(0.0, |prev| (now - prev).clamp(0.0, MAX_SIM_DT_S));
        self.last_tick = Some(now);
        let (tl, _) = self.ensure_cached(preview);
        let total = tl.total_time_s();
        if total <= 0.0 {
            self.position_s = Some(0.0);
            self.playing = false;
            return false;
        }
        let current = self.position_s.unwrap_or(0.0);
        let next = (current + dt * speed).clamp(0.0, total);
        self.position_s = Some(next);
        if next >= total {
            self.playing = false;
            self.last_tick = None;
        }
        self.playing
    }

    /// Toggle playback, restarting from `0.0` when currently at the end or static preview.
    pub fn play_or_pause(&mut self, preview: &Preview, now: f64) {
        let total = self.ensure_cached(preview).0.total_time_s();
        if self.playing {
            self.playing = false;
            self.last_tick = None;
        } else if total > 0.0 {
            if self.position_s.is_none_or(|t| t >= total) {
                self.position_s = Some(0.0);
            }
            self.playing = true;
            self.last_tick = now.is_finite().then_some(now);
        }
    }

    /// Stop playback and move the head back to the start of the timeline.
    pub fn reset(&mut self) {
        self.playing = false;
        self.position_s = Some(0.0);
        self.last_tick = None;
    }

    /// Stop playback and return to the full static preview.
    pub fn show_all(&mut self) {
        self.playing = false;
        self.position_s = None;
        self.last_tick = None;
    }

    /// Pause playback and jump `delta` move endpoints forward or backward along the timeline.
    pub fn step_by(&mut self, preview: &Preview, delta: isize) {
        self.playing = false;
        self.last_tick = None;
        let current_pos = self.position_s;
        let (tl, _) = self.ensure_cached(preview);
        if tl.is_empty() {
            return;
        }
        let total = tl.total_time_s();
        let eps = 1e-9 * total.max(1.0);
        let current_t = current_pos.unwrap_or(total).clamp(0.0, total);
        let next_step = if delta > 0 {
            let completed = tl.completed_steps(current_t);
            completed.saturating_add(delta.unsigned_abs()).min(tl.len())
        } else if delta < 0 {
            let active_step = tl.step_at_time((current_t - eps).max(0.0));
            active_step.saturating_sub(delta.unsigned_abs())
        } else {
            self.position_s = Some(current_t);
            return;
        };
        self.position_s = Some(tl.time_at_step(next_step));
    }

    /// Change the active pass filter, keeping playback paused and resetting position cleanly.
    pub fn set_pass_filter(&mut self, filter: Option<u32>) {
        if self.pass_filter != filter {
            self.pass_filter = filter;
            self.playing = false;
            self.last_tick = None;
            self.position_s = filter.map(|_| 0.0);
            self.cached_key = None;
            self.timeline = None;
            self.op_spans.clear();
            self.stats = None;
            self.cached_overlay = None;
        }
    }
}

/// Format an estimated duration cleanly for UI labels (`0.0 s`, `12.4 s`, `1m 24s`, `1h 05m 12s`).
pub fn format_duration(seconds: f64) -> String {
    if !seconds.is_finite() || seconds <= 0.0 {
        return "0.0 s".to_string();
    }
    if seconds < 60.0 {
        return format!("{seconds:.1} s");
    }
    let total_s = seconds.round() as u64;
    let hours = total_s / 3600;
    let mins = (total_s % 3600) / 60;
    let secs = total_s % 60;
    if hours > 0 {
        format!("{hours}h {mins:02}m {secs:02}s")
    } else {
        format!("{mins}m {secs:02}s")
    }
}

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
    /// Cached rapid/travel segments for the full static preview.
    travel: Vec<stencilcraft_ui_egui::GcodeTravelSegment>,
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
            .max_rows(20)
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
    full_stats: Option<PreviewStats>,
    pub simulation: CutSimulationState,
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
            self.full_stats = None;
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
        self.full_stats = None;
        // The painted overlay was built while the job was still running (empty); the
        // landed program replaces it on the next frame.
        self.overlay = None;
        self.state = match outcome {
            JobOutcome::Ready { report, preview } => {
                let max_pass = preview.moves.iter().map(|mv| mv.pass).max().unwrap_or(0);
                self.simulation.reset_for_new_preview(max_pass);
                self.full_stats = Some(preview.stats(None, DEFAULT_RAPID_MM_PER_MIN));
                self.line_index = Some(GcodeLineIndex::build(&report.text));
                GcodePreviewState::Ready { report, preview }
            }
            JobOutcome::Error(error) => {
                self.simulation.reset_for_new_preview(0);
                GcodePreviewState::Error(error)
            }
            JobOutcome::Cancelled => {
                self.simulation.reset_for_new_preview(0);
                GcodePreviewState::Cancelled
            }
        };
    }

    fn start(&mut self, doc: &Document, settings: &GcodeSettings, now: Option<f64>) {
        self.abandon();
        self.pending_since = None;
        self.overlay = None;
        self.line_index = None;
        self.full_stats = None;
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
        self.full_stats = None;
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

    /// Advance active simulation playback when the preview is ready.
    pub fn advance_simulation(&mut self, now: f64) -> bool {
        match &self.state {
            GcodePreviewState::Ready { preview, .. } => self.simulation.advance(preview, now),
            _ => false,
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
        &[stencilcraft_ui_egui::GcodeTravelSegment],
    ) {
        if self
            .overlay
            .as_ref()
            .is_none_or(|cached| cached.colours != colours || cached.width_mm != width_mm)
        {
            let mut paths = Vec::new();
            let mut travel = Vec::new();
            let mut rasters = Vec::new();
            let mut textures = Vec::new();
            if let GcodePreviewState::Ready { preview, .. } = &self.state {
                travel = build_travel_segments(preview, None);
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
                travel,
                rasters,
                _textures: textures,
            });
        }
        self.overlay
            .as_ref()
            .map(|cached| {
                (
                    cached.paths.as_slice(),
                    cached.rasters.as_slice(),
                    cached.travel.as_slice(),
                )
            })
            .unwrap_or((&[], &[], &[]))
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

/// Build all travel segments for `preview` (optionally filtered to a single pass).
pub fn build_travel_segments(
    preview: &Preview,
    pass_filter: Option<u32>,
) -> Vec<stencilcraft_ui_egui::GcodeTravelSegment> {
    preview
        .moves
        .iter()
        .filter(|mv| mv.kind == MoveKind::Travel && pass_filter.is_none_or(|p| mv.pass == p))
        .map(|mv| stencilcraft_ui_egui::GcodeTravelSegment {
            from: stencilcraft_geom::Point::new(mv.from.x, mv.from.y),
            to: stencilcraft_geom::Point::new(mv.to.x, mv.to.y),
        })
        .collect()
}

fn push_cut_segment(
    out: &mut Vec<stencilcraft_ui_egui::GcodePreviewPath>,
    colour: egui::Color32,
    width_mm: f32,
    from: stencilcraft_geom::Point,
    to: stencilcraft_geom::Point,
) {
    if let Some(last) = out.last_mut()
        && last.colour == colour
        && last
            .points
            .last()
            .is_some_and(|p| (*p - from).hypot() <= 1e-6)
    {
        last.points.push(to);
        return;
    }
    out.push(stencilcraft_ui_egui::GcodePreviewPath {
        colour,
        points: vec![from, to],
        closed: false,
        width_mm,
    });
}

fn build_op_spans(
    timeline: &PreviewTimeline,
    moves: &[stencilcraft_gcode::preview::PreviewMove],
) -> Vec<std::ops::Range<usize>> {
    let indices = timeline.indices();
    if indices.is_empty() {
        return Vec::new();
    }
    let mut spans = Vec::new();
    let mut start = 0usize;
    let mut current_op = moves.get(indices[0]).and_then(|mv| mv.operation);
    for (tl_idx, &move_idx) in indices.iter().enumerate().skip(1) {
        let op = moves.get(move_idx).and_then(|mv| mv.operation);
        if op != current_op {
            spans.push(start..tl_idx);
            start = tl_idx;
            current_op = op;
        }
    }
    spans.push(start..indices.len());
    spans
}

/// Build the live simulation overlay (completed cuts, remaining cuts, travel segments, and
/// active head marker). Pure and independent of `StencilApp` for reuse in Make.
pub fn build_simulation_overlay(
    doc: &Document,
    preview: &Preview,
    sim: &mut CutSimulationState,
    colours: &[(u64, egui::Color32)],
    width_mm: f32,
) -> stencilcraft_ui_egui::GcodeSimulationOverlay {
    let op_colour_by_index: Vec<egui::Color32> = doc
        .operations
        .iter()
        .filter(|op| !op.kind.is_guide())
        .map(|op| {
            colours
                .iter()
                .find(|(id, _)| *id == op.id)
                .map(|(_, c)| *c)
                .unwrap_or(egui::Color32::WHITE)
        })
        .collect();
    let show_travel = sim.show_travel;
    let position_s = sim.position_s;
    let _ = sim.ensure_cached(preview);
    let Some(timeline) = sim.timeline.as_ref() else {
        return stencilcraft_ui_egui::GcodeSimulationOverlay::default();
    };
    let spans = &sim.op_spans;
    let sample = position_s.and_then(|t| timeline.sample_at_time(&preview.moves, t));
    let mut completed_cuts = Vec::new();
    let mut remaining_cuts = Vec::new();
    let mut travel_segments = Vec::new();
    let indices = timeline.indices();
    let timeline_len = indices.len();

    let selected: Vec<usize> = if timeline_len <= MAX_SIMULATION_MOVES {
        (0..timeline_len).collect()
    } else {
        let mut order: Vec<usize> = (0..spans.len()).collect();
        order.sort_by_key(|&i| spans[i].len());
        let mut budgets = vec![0usize; spans.len()];
        let mut remaining_budget = MAX_SIMULATION_MOVES;
        for (pos, &span_idx) in order.iter().enumerate() {
            let spans_left = order.len() - pos;
            let share = remaining_budget / spans_left;
            let take = spans[span_idx].len().min(share);
            budgets[span_idx] = take;
            remaining_budget = remaining_budget.saturating_sub(take);
        }

        let mut picked = Vec::with_capacity(MAX_SIMULATION_MOVES + 2 * SIM_ACTIVE_WINDOW + 4);
        for (span, budget) in spans.iter().zip(budgets) {
            let span_len = span.len();
            if span_len == 0 || budget == 0 {
                continue;
            }
            if budget >= span_len {
                picked.extend(span.clone());
                continue;
            }
            // Perform bucket scaling in u64 to prevent usize overflow on wasm32.
            let bucket_offset = |bucket: usize| -> usize {
                let scaled = (bucket as u64) * (span_len as u64) / (budget as u64);
                usize::try_from(scaled).map_or(span_len, |off| off.min(span_len))
            };
            for bucket in 0..budget {
                let base = span.start.saturating_add(bucket_offset(bucket));
                let bucket_end = span
                    .start
                    .saturating_add(bucket_offset(bucket + 1))
                    .min(timeline_len);
                let probe_end = base.saturating_add(4).min(bucket_end);
                let mut saw_cut = false;
                let mut saw_travel = !show_travel;
                for tl_idx in base..probe_end {
                    let Some(mv) = indices.get(tl_idx).and_then(|&i| preview.moves.get(i)) else {
                        continue;
                    };
                    match mv.kind {
                        MoveKind::Cut if !saw_cut => {
                            picked.push(tl_idx);
                            saw_cut = true;
                        }
                        MoveKind::Travel if !saw_travel => {
                            picked.push(tl_idx);
                            saw_travel = true;
                        }
                        _ => {}
                    }
                    if saw_cut && saw_travel {
                        break;
                    }
                }
            }
        }
        if let Some(active) = sample {
            let start = active.timeline_index.saturating_sub(SIM_ACTIVE_WINDOW);
            let end = active
                .timeline_index
                .saturating_add(SIM_ACTIVE_WINDOW)
                .min(timeline_len - 1);
            picked.extend(start..=end);
        }
        picked.sort_unstable();
        picked.dedup();
        picked
    };

    for tl_idx in selected {
        let Some(&move_idx) = indices.get(tl_idx) else {
            continue;
        };
        let Some(mv) = preview.moves.get(move_idx) else {
            continue;
        };
        let from = stencilcraft_geom::Point::new(mv.from.x, mv.from.y);
        let to = stencilcraft_geom::Point::new(mv.to.x, mv.to.y);
        let colour = mv
            .operation
            .and_then(|idx| op_colour_by_index.get(idx).copied())
            .unwrap_or(egui::Color32::WHITE);
        match sample {
            Some(active) if tl_idx == active.timeline_index => {
                let head = stencilcraft_geom::Point::new(active.head.x, active.head.y);
                match mv.kind {
                    MoveKind::Cut => {
                        if active.move_fraction > 0.0 {
                            push_cut_segment(&mut completed_cuts, colour, width_mm, from, head);
                        }
                        if active.move_fraction < 1.0 {
                            push_cut_segment(&mut remaining_cuts, colour, width_mm, head, to);
                        }
                    }
                    MoveKind::Travel if show_travel && active.move_fraction > 0.0 => {
                        travel_segments
                            .push(stencilcraft_ui_egui::GcodeTravelSegment { from, to: head });
                    }
                    MoveKind::Travel => {}
                }
            }
            Some(active) if tl_idx > active.timeline_index => {
                if mv.kind == MoveKind::Cut {
                    push_cut_segment(&mut remaining_cuts, colour, width_mm, from, to);
                }
            }
            _ => match mv.kind {
                MoveKind::Cut => {
                    push_cut_segment(&mut completed_cuts, colour, width_mm, from, to);
                }
                MoveKind::Travel if show_travel => {
                    travel_segments.push(stencilcraft_ui_egui::GcodeTravelSegment { from, to });
                }
                MoveKind::Travel => {}
            },
        }
    }

    let head = sample.map(|active| stencilcraft_ui_egui::GcodeSimulationHead {
        pos: stencilcraft_geom::Point::new(active.head.x, active.head.y),
        cutting: active.active_kind == MoveKind::Cut,
        colour: active
            .active_operation
            .and_then(|idx| op_colour_by_index.get(idx).copied())
            .unwrap_or(egui::Color32::WHITE),
    });

    stencilcraft_ui_egui::GcodeSimulationOverlay {
        completed_cuts,
        remaining_cuts,
        travel_segments,
        head,
    }
}

/// Self-contained simulation controls section, independent of `StencilApp` so the future
/// Make workspace can embed it directly.
pub fn show_simulation_section(
    ui: &mut egui::Ui,
    preview: &Preview,
    sim: &mut CutSimulationState,
    board_mm: Option<(f64, f64)>,
    now: f64,
) {
    let position_s = sim.position_s;
    let rapid = if sim.rapid_mm_per_min.is_finite() && sim.rapid_mm_per_min > 0.0 {
        sim.rapid_mm_per_min
    } else {
        DEFAULT_RAPID_MM_PER_MIN
    };
    let (timeline, stats) = sim.ensure_cached(preview);
    let total_time_s = timeline.total_time_s();
    let timeline_len = timeline.len();
    let cut_len = stats.cut_length_mm;
    let travel_len = stats.travel_length_mm;
    let cut_time_s = stats.cut_time_s;
    let travel_time_s = stats.travel_time_s;
    let max_pass = stats.max_pass;
    let cut_extents = stats.cut_extents;
    let current_sample = position_s.and_then(|t| timeline.sample_at_time(&preview.moves, t));
    let current_step = position_s.map_or(timeline_len, |t| timeline.step_at_time(t));

    let mut toggle_play = false;
    let mut reset = false;
    let mut show_all = false;
    let mut step_delta: isize = 0;
    let mut scrubbed: Option<f64> = None;
    let mut next_speed = sim.speed;
    let mut next_show_travel = sim.show_travel;
    let mut next_pass_filter = sim.pass_filter;

    let total_label = format_duration(cut_time_s + travel_time_s);
    let cut_summary = format!("{} · {cut_len:.1} mm", format_duration(cut_time_s));
    let travel_summary = format!("{} · {travel_len:.1} mm", format_duration(travel_time_s));
    let extents_summary =
        cut_extents.map(|e| format!("{:.1} × {:.1} mm", e.width_mm(), e.height_mm()));
    let exceeds_bounds = cut_extents
        .zip(board_mm)
        .is_some_and(|(extents, (bw, bh))| extents.exceeds_bounds(bw, bh));

    Stack::new().fill_width().gap(Gap::Row).show(ui, |ui, _| {
        Stack::new()
            .framed_surface(SurfaceKind::Sunken)
            .pad(Pad::Regular)
            .fill_width()
            .gap(Gap::Tight)
            .show(ui, |ui, _| {
                Row::new()
                    .fill_width()
                    .gap(Gap::Tight)
                    .center_line()
                    .show(ui, |ui, _| {
                        let _ = Text::new(i18n::t("Est. time"))
                            .role(TypeRole::Label)
                            .shade(Shade::Muted)
                            .show(ui);
                        let _ = Text::new(total_label.clone())
                            .role(TypeRole::Title)
                            .show(ui);
                    });
                Divider::horizontal().show(ui);
                FieldGroup::new(i18n::t("Summary"))
                    .labels(LabelScheme::Inspector)
                    .gap(Gap::Tight)
                    .show(ui, |ui, _| {
                        Field::new(i18n::t("Cut"))
                            .value(cut_summary.clone())
                            .show(ui, |ui, _| {
                                let _ = Text::new(cut_summary.clone())
                                    .role(TypeRole::Caption)
                                    .elide(Elide::End)
                                    .show(ui);
                            });
                        Field::new(i18n::t("Travel"))
                            .value(travel_summary.clone())
                            .show(ui, |ui, _| {
                                let _ = Text::new(travel_summary.clone())
                                    .role(TypeRole::Caption)
                                    .elide(Elide::End)
                                    .show(ui);
                            });
                        if let Some(ext_text) = extents_summary.as_ref() {
                            Field::new(i18n::t("Extents")).value(ext_text.clone()).show(
                                ui,
                                |ui, _| {
                                    let _ = Text::new(ext_text.clone())
                                        .role(TypeRole::Caption)
                                        .elide(Elide::End)
                                        .show(ui);
                                },
                            );
                        }
                    });
                let _ = Text::new(i18n::fill(
                    "Travel estimate assumes {rapid} mm/min rapid.",
                    &[("rapid", &format!("{rapid:.0}"))],
                ))
                .role(TypeRole::Caption)
                .shade(Shade::Muted)
                .show(ui);
            });

        if exceeds_bounds {
            let _ = Notice::new(
                Tone::Warn,
                i18n::t("Emitted cuts extend outside the design sheet."),
            )
            .layout(NoticeLayout::Card)
            .sizing(Sizing::FillWidth)
            .show(ui);
        }

        Section::new(i18n::t("Simulation"))
            .id_salt("gcode-preview-simulation")
            .initially_open(true)
            .show(ui, |ui, _| {
                let has_moves = timeline_len > 0;
                let eps = 1e-9 * total_time_s.max(1.0);
                let can_prev = has_moves && position_s.is_none_or(|t| t > eps);
                let can_next = has_moves && position_s.is_some_and(|t| t + eps < total_time_s);
                Row::new().gap(Gap::Tight).center_line().show(ui, |ui, _| {
                    let (play_label, play_icon) = if sim.playing {
                        ("Pause", "pause_filled")
                    } else {
                        ("Play", "play_filled")
                    };
                    if Button::new(i18n::t(play_label))
                        .icon(IconId::new(play_icon))
                        .variant(Variant::PRIMARY)
                        .size(ControlSize::Sm)
                        .enabled(has_moves)
                        .show(ui)
                        .clicked()
                    {
                        toggle_play = true;
                    }
                    if IconButton::new(IconId::new("reset"))
                        .label(i18n::t("Reset"))
                        .tooltip(i18n::t("Reset to start"))
                        .size(ControlSize::Sm)
                        .enabled(has_moves)
                        .show(ui)
                        .clicked()
                    {
                        reset = true;
                    }
                    if IconButton::new(IconId::new("step_back_filled"))
                        .label(i18n::t("Prev"))
                        .tooltip(i18n::t("Previous move"))
                        .size(ControlSize::Sm)
                        .enabled(can_prev)
                        .show(ui)
                        .clicked()
                    {
                        step_delta = -1;
                    }
                    if IconButton::new(IconId::new("step_forward_filled"))
                        .label(i18n::t("Next"))
                        .tooltip(i18n::t("Next move"))
                        .size(ControlSize::Sm)
                        .enabled(can_next)
                        .show(ui)
                        .clicked()
                    {
                        step_delta = 1;
                    }
                    if sim.position_s.is_some()
                        && Button::new(i18n::t("All"))
                            .variant(Variant::SECONDARY)
                            .size(ControlSize::Sm)
                            .tooltip(i18n::t("Show full program"))
                            .show(ui)
                            .clicked()
                    {
                        show_all = true;
                    }
                });

                if total_time_s > 0.0 {
                    let shown_t = sim
                        .position_s
                        .unwrap_or(total_time_s)
                        .clamp(0.0, total_time_s);
                    let step = (total_time_s / 500.0).max(0.001);
                    let value_text = format!(
                        "{} / {}",
                        format_duration(shown_t),
                        format_duration(total_time_s),
                    );
                    let edit = Slider::new(Bind::given(shown_t), 0.0..=total_time_s)
                        .label(i18n::t("Progress"))
                        .step(step)
                        .value_text(value_text)
                        .show(ui);
                    if let Some(value) = edit.events.value() {
                        scrubbed = Some(*value);
                    }
                }

                if let Some(active) = current_sample {
                    let return_label = i18n::t("Return");
                    let op_name = active
                        .active_operation
                        .and_then(|idx| preview.operations.get(idx))
                        .map_or(return_label.as_str(), |op| op.name.as_str());
                    let detail = if active.active_pass > 0 {
                        format!("{op_name} · {} {}", i18n::t("pass"), active.active_pass)
                    } else {
                        op_name.to_string()
                    };
                    let (kind_label, kind_tone) = match active.active_kind {
                        MoveKind::Cut => (i18n::t("Cutting"), Tone::Accent),
                        MoveKind::Travel => (i18n::t("Travel"), Tone::Neutral),
                    };
                    Stack::new().fill_width().gap(Gap::Tight).show(ui, |ui, _| {
                        Row::new()
                            .fill_width()
                            .gap(Gap::Tight)
                            .center_line()
                            .show(ui, |ui, _| {
                                let _ = Badge::new(kind_label.clone())
                                    .shape(BadgeShape::Tag)
                                    .variant(Variant::look(Emphasis::Soft, kind_tone))
                                    .show(ui);
                                let _ = Text::new(detail.clone())
                                    .role(TypeRole::Caption)
                                    .elide(Elide::End)
                                    .show(ui);
                            });
                        let _ = Text::new(format!(
                            "{} / {} · {current_step}/{timeline_len}",
                            format_duration(active.elapsed_s),
                            format_duration(active.total_time_s),
                        ))
                        .role(TypeRole::Mono)
                        .shade(Shade::Muted)
                        .elide(Elide::End)
                        .show(ui);
                    });
                } else if has_moves {
                    Row::new()
                        .fill_width()
                        .gap(Gap::Tight)
                        .center_line()
                        .show(ui, |ui, _| {
                            let _ = Badge::new(i18n::t("Full"))
                                .shape(BadgeShape::Tag)
                                .variant(Variant::look(Emphasis::Soft, Tone::Neutral))
                                .show(ui);
                            let _ = Text::new(format!(
                                "{} ({timeline_len} moves)",
                                i18n::t("Showing full program"),
                            ))
                            .role(TypeRole::Caption)
                            .shade(Shade::Muted)
                            .elide(Elide::End)
                            .show(ui);
                        });
                }

                let speed_entries: Vec<Entry<f64>> = SIMULATION_SPEEDS
                    .iter()
                    .map(|&s| Entry::new(s, format!("{s:.0}x")))
                    .collect();
                let mut pass_entries: Vec<Entry<Option<u32>>> = Vec::new();
                if max_pass > 1 {
                    pass_entries.push(Entry::new(None, i18n::t("All passes")));
                    for pass in 1..=max_pass {
                        pass_entries.push(Entry::new(
                            Some(pass),
                            i18n::fill("Pass {pass}", &[("pass", &pass.to_string())]),
                        ));
                    }
                }

                FieldGroup::new(i18n::t("Playback options"))
                    .labels(LabelScheme::Inspector)
                    .gap(Gap::Tight)
                    .show(ui, |ui, _| {
                        Field::new(i18n::t("Speed")).show(ui, |ui, _| {
                            let _ = Segmented::new(
                                i18n::t("Speed"),
                                Bind::bound(&mut next_speed),
                                &speed_entries,
                            )
                            .id_salt("gcode-sim-speed")
                            .sizing(Sizing::FillWidth)
                            .show(ui);
                        });
                        if max_pass > 1 {
                            Field::new(i18n::t("Pass")).show(ui, |ui, _| {
                                let edit = Select::new(
                                    i18n::t("Pass"),
                                    Bind::given(next_pass_filter),
                                    &pass_entries,
                                )
                                .id_salt("gcode-sim-pass")
                                .show(ui);
                                if let Some(value) = edit.events.value() {
                                    next_pass_filter = *value;
                                }
                            });
                        }
                    });

                let _ = Checkbox::new(Bind::bound(&mut next_show_travel))
                    .label(i18n::t("Show travel moves"))
                    .id_salt("gcode-sim-show-travel")
                    .show(ui);
            });
    });

    sim.speed = next_speed;
    sim.show_travel = next_show_travel;
    if next_pass_filter != sim.pass_filter {
        sim.set_pass_filter(next_pass_filter);
    }
    if toggle_play {
        sim.play_or_pause(preview, now);
    } else if reset {
        sim.reset();
    } else if show_all {
        sim.show_all();
    } else if step_delta != 0 {
        sim.step_by(preview, step_delta);
    } else if let Some(t) = scrubbed {
        sim.playing = false;
        sim.last_tick = None;
        sim.position_s = Some(t);
    }
}

/// Status category for styling legend badges without parsing translated strings.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LegendStatus {
    Emitted,
    Empty,
    Skipped,
}

/// One legend row: the document operation's name, the emission label, and the parsed result.
#[derive(Clone, Debug)]
pub struct GcodeLegendRow {
    pub name: String,
    pub label: String,
    pub status: String,
    pub status_kind: LegendStatus,
    pub power: Option<u32>,
    pub feed: Option<f64>,
    pub passes: Option<u32>,
    pub stats: Option<OperationStats>,
    pub colour: egui::Color32,
}

/// Pair each parsed operation with the document operation that produced it, in emission
/// order, reusing precomputed per-operation stats.
pub fn legend_rows_with_stats(
    doc: &Document,
    preview: &Preview,
    op_stats: &[OperationStats],
    colour: impl Fn(&Operation) -> egui::Color32,
) -> Vec<GcodeLegendRow> {
    doc.operations
        .iter()
        .filter(|op| !op.kind.is_guide())
        .zip(&preview.operations)
        .enumerate()
        .map(|(index, (op, parsed))| GcodeLegendRow {
            name: op.name.clone(),
            label: crate::operations::emission_label(op.kind),
            status: status_text(&parsed.status),
            status_kind: match parsed.status {
                PreviewStatus::Emitted => LegendStatus::Emitted,
                PreviewStatus::Empty(_) => LegendStatus::Empty,
                PreviewStatus::Skipped(_) => LegendStatus::Skipped,
            },
            power: parsed.power,
            feed: parsed.feed,
            passes: parsed.passes,
            stats: op_stats.get(index).copied().filter(|s| s.move_count > 0),
            colour: colour(op),
        })
        .collect()
}

/// Pair each parsed operation with the document operation that produced it, in emission
/// order. Guides are never emitted, so they are filtered out on both sides.
pub fn legend_rows(
    doc: &Document,
    preview: &Preview,
    colour: impl Fn(&Operation) -> egui::Color32,
) -> Vec<GcodeLegendRow> {
    let op_stats = preview.stats(None, DEFAULT_RAPID_MM_PER_MIN).operations;
    legend_rows_with_stats(doc, preview, &op_stats, colour)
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
        let mut dim_before = self.preview_dim_before;
        let mut changed = false;
        let mut cancel_requested = false;
        let mut refresh_requested = false;

        let _ = Panel::new(i18n::t("G-code Preview"))
            .id_salt("stencilcraft-gcode-preview-panel")
            .footer_edge(FooterEdge::Ruled)
            .footer(|ui, _| {
                let edit = SliderField::new(i18n::t("Canvas dim"), Bind::given(dim), 0.0..=0.7)
                    .id_salt("preview-dim")
                    .step(0.01)
                    .show(ui);
                changed |= crate::apply_edit(&mut dim, &mut dim_before, &edit.events);
            })
            .show(ui, |ui, _| match &self.gcode_preview_cache.state {
                GcodePreviewState::Pending => {
                    Stack::new().fill_width().gap(Gap::Tight).show(ui, |ui, _| {
                        let _ = Progress::indeterminate()
                            .label(i18n::t("Preview updating…"))
                            .show(ui);
                        let _ = Text::new(i18n::t("Preview updating…"))
                            .role(TypeRole::Caption)
                            .shade(Shade::Muted)
                            .show(ui);
                    });
                }
                GcodePreviewState::Running { .. } => {
                    let elapsed = self.gcode_preview_cache.elapsed(now);
                    let strokes = self.gcode_preview_cache.strokes();
                    let stage = self.gcode_preview_cache.stage();
                    let doing = if stage >= STAGE_PARSE {
                        i18n::t("Reading the preview…")
                    } else {
                        i18n::t("Generating G-code…")
                    };
                    Stack::new().fill_width().gap(Gap::Tight).show(ui, |ui, _| {
                        Row::new()
                            .fill_width()
                            .gap(Gap::Tight)
                            .center_line()
                            .show(ui, |ui, _| {
                                let _ = Progress::indeterminate()
                                    .label(i18n::t("Preview updating…"))
                                    .show(ui);
                                if Button::new(i18n::t("Cancel"))
                                    .size(ControlSize::Sm)
                                    .show(ui)
                                    .clicked()
                                {
                                    cancel_requested = true;
                                }
                            });
                        let _ = Text::new(format!("{doing} {strokes} strokes · {elapsed:.1} s"))
                            .role(TypeRole::Caption)
                            .shade(Shade::Muted)
                            .show(ui);
                    });
                }
                GcodePreviewState::Cancelled => {
                    Stack::new().fill_width().gap(Gap::Row).show(ui, |ui, _| {
                        let _ = Notice::new(Tone::Neutral, i18n::t("Preview cancelled"))
                            .layout(NoticeLayout::Card)
                            .sizing(Sizing::FillWidth)
                            .show(ui);
                        if Button::new(i18n::t("Refresh preview"))
                            .icon(IconId::new("refresh"))
                            .size(ControlSize::Sm)
                            .show(ui)
                            .clicked()
                        {
                            refresh_requested = true;
                        }
                    });
                }
                GcodePreviewState::Error(error) => {
                    let _ = Notice::new(Tone::Bad, error.clone())
                        .title(i18n::t("G-code preview error"))
                        .layout(NoticeLayout::Card)
                        .sizing(Sizing::FillWidth)
                        .show(ui);
                }
                GcodePreviewState::Ready { report, preview } => {
                    let op_colours: Vec<(u64, egui::Color32)> = self
                        .engine
                        .doc
                        .operations
                        .iter()
                        .filter(|op| !op.kind.is_guide())
                        .map(|op| (op.id, self.operation_colour(op)))
                        .collect();
                    let lookup = |op: &Operation| {
                        op_colours
                            .iter()
                            .find(|(id, _)| *id == op.id)
                            .map_or(egui::Color32::WHITE, |(_, c)| *c)
                    };
                    let rows = if let Some(stats) = &self.gcode_preview_cache.full_stats {
                        legend_rows_with_stats(&self.engine.doc, preview, &stats.operations, lookup)
                    } else {
                        legend_rows(&self.engine.doc, preview, lookup)
                    };
                    let paths: usize = preview.operations.iter().map(|op| op.paths.len()).sum();
                    let board = Some((
                        self.engine.doc.board.width_mm,
                        self.engine.doc.board.height_mm,
                    ));
                    show_simulation_section(
                        ui,
                        preview,
                        &mut self.gcode_preview_cache.simulation,
                        board,
                        now,
                    );
                    #[cfg(not(test))]
                    if self.gcode_preview_cache.simulation.playing {
                        craft_ui::runtime::frame::request_repaint(ui.ctx());
                    }

                    let ops_summary = format!("{} · {paths} paths", rows.len());
                    Section::new(i18n::t("Operations"))
                        .id_salt("gcode-preview-operations")
                        .initially_open(true)
                        .controls(|ui, _| {
                            let _ = Text::new(ops_summary.clone())
                                .role(TypeRole::Caption)
                                .shade(Shade::Muted)
                                .show(ui);
                        })
                        .show(ui, |ui, _| {
                            if paths == 0 {
                                let _ = Text::new(i18n::t("No emitted paths."))
                                    .role(TypeRole::Caption)
                                    .shade(Shade::Muted)
                                    .show(ui);
                            }
                            for (idx, row) in rows.iter().enumerate() {
                                if idx > 0 {
                                    Divider::horizontal().show(ui);
                                }
                                draw_legend_row(ui, row);
                            }
                        });

                    if !report.warnings.is_empty() {
                        let warn_count = report.warnings.len().min(u32::MAX as usize) as u32;
                        Section::new(i18n::t("Warnings"))
                            .id_salt("gcode-preview-warnings")
                            .initially_open(true)
                            .controls(|ui, _| {
                                let _ = Badge::count(warn_count)
                                    .variant(Variant::look(Emphasis::Soft, Tone::Warn))
                                    .show(ui);
                            })
                            .show(ui, |ui, _| {
                                if report.warnings.len() == 1 {
                                    let _ = Notice::new(Tone::Warn, report.warnings[0].clone())
                                        .layout(NoticeLayout::Card)
                                        .sizing(Sizing::FillWidth)
                                        .show(ui);
                                } else {
                                    let _ = Notice::new(Tone::Warn, i18n::t("Export warnings"))
                                        .lines(report.warnings.iter().cloned())
                                        .layout(NoticeLayout::Card)
                                        .sizing(Sizing::FillWidth)
                                        .show(ui);
                                }
                            });
                    }

                    if let Some(index) = &self.gcode_preview_cache.line_index
                        && !index.is_empty()
                    {
                        let line_count = index.len().to_string();
                        Section::new(i18n::t("G-code lines"))
                            .id_salt("gcode-preview-lines")
                            .initially_open(false)
                            .controls(|ui, _| {
                                let _ = Text::new(line_count.clone())
                                    .role(TypeRole::Caption)
                                    .shade(Shade::Muted)
                                    .show(ui);
                            })
                            .show(ui, |ui, _| {
                                index.show_lines(ui, &report.text);
                            });
                    }
                }
            });

        self.preview_dim_before = dim_before;
        if changed {
            self.prefs.gcode_preview_dim = dim as f32;
            if self.preview_dim_before.is_none() {
                self.save_prefs();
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
        let settings = crate::desktop_gcode_settings();
        self.gcode_preview_cache
            .refresh_now(instance, revision, &settings, &self.engine.doc);
    }

    /// The emitted paths, raster bitmaps, and travel segments, matched to their operation's
    /// colour, in millimetres.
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
        let (paths, rasters, _) = self
            .gcode_preview_cache
            .overlay(doc, &colours, width_mm, ctx);
        (paths, rasters)
    }

    /// Return the static paths, raster bitmaps, and optional travel segments in one borrow.
    pub(crate) fn gcode_preview_static_overlay(
        &mut self,
        doc: &Document,
        ctx: &egui::Context,
    ) -> (
        &[stencilcraft_ui_egui::GcodePreviewPath],
        &[stencilcraft_ui_egui::GcodeRasterQuad],
        &[stencilcraft_ui_egui::GcodeTravelSegment],
    ) {
        let show_travel = self.gcode_preview_cache.simulation.show_travel;
        let colours: Vec<(u64, egui::Color32)> = doc
            .operations
            .iter()
            .filter(|op| !op.kind.is_guide())
            .map(|op| (op.id, self.operation_colour(op)))
            .collect();
        let width_mm = preview_line_width_mm(doc.kerf.width_mm);
        let (paths, rasters, travel) = self
            .gcode_preview_cache
            .overlay(doc, &colours, width_mm, ctx);
        (paths, rasters, if show_travel { travel } else { &[] })
    }

    /// Return the live simulation overlay (cached across unchanged frames) when scrubbing,
    /// playing, or filtering by pass.
    pub(crate) fn gcode_preview_simulation_overlay(
        &mut self,
        doc: &Document,
    ) -> Option<&stencilcraft_ui_egui::GcodeSimulationOverlay> {
        if !self
            .gcode_preview_cache
            .simulation
            .is_scrubbing_or_filtered()
        {
            return None;
        }
        let colours: Vec<(u64, egui::Color32)> = doc
            .operations
            .iter()
            .filter(|op| !op.kind.is_guide())
            .map(|op| (op.id, self.operation_colour(op)))
            .collect();
        let width_mm = preview_line_width_mm(doc.kerf.width_mm);
        match &self.gcode_preview_cache.state {
            GcodePreviewState::Ready { preview, .. } => Some(
                self.gcode_preview_cache
                    .simulation
                    .simulation_overlay(doc, preview, &colours, width_mm),
            ),
            _ => None,
        }
    }
}

fn draw_legend_row(ui: &mut egui::Ui, row: &GcodeLegendRow) {
    let status_tone = match row.status_kind {
        LegendStatus::Emitted => Tone::Good,
        LegendStatus::Empty => Tone::Neutral,
        LegendStatus::Skipped => Tone::Warn,
    };
    Stack::new().fill_width().gap(Gap::Tight).show(ui, |ui, _| {
        Row::new()
            .fill_width()
            .gap(Gap::Tight)
            .center_line()
            .show(ui, |ui, _| {
                crate::panels::colour_sample(ui, row.colour);
                let _ = Text::new(format!("{} · {}", row.name, row.label))
                    .role(TypeRole::Label)
                    .elide(Elide::End)
                    .show(ui);
                let _ = Badge::new(row.status.clone())
                    .shape(BadgeShape::Tag)
                    .variant(Variant::look(Emphasis::Soft, status_tone))
                    .show(ui);
            });
        let settings = settings_text(row.power, row.feed, row.passes);
        if !settings.is_empty() {
            let _ = Text::new(settings)
                .role(TypeRole::Caption)
                .shade(Shade::Muted)
                .show(ui);
        }
        if let Some(stats) = row.stats {
            let _ = Text::new(format!(
                "{:.1} mm {} · ~{}",
                stats.cut_length_mm,
                i18n::t("cut"),
                format_duration(stats.total_time_s()),
            ))
            .role(TypeRole::Caption)
            .shade(Shade::Muted)
            .show(ui);
        }
    });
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
            moves: Vec::new(),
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

    #[test]
    fn simulation_play_pause_advance_and_auto_stop_at_end() {
        let parsed = stencilcraft_gcode::preview::parse(
            "; operation cut (cut)\nG0 X10 Y0\nM3 S500\nG1 X20 Y0 F600\nM5\n",
        )
        .unwrap();
        let mut sim = CutSimulationState::default();
        assert!(!sim.playing);
        assert_eq!(sim.position_s, None);

        // Start playback from 0.0 s (total time = 0.2 travel + 1.0 cut = 1.2 s).
        sim.play_or_pause(&parsed, 10.0);
        assert!(sim.playing);
        assert_eq!(sim.position_s, Some(0.0));

        // Large dt is clamped to 0.25 s.
        sim.speed = 2.0;
        assert!(sim.advance(&parsed, 20.0));
        assert!((sim.position_s.unwrap() - 0.5).abs() < 1e-9);

        // Pause and resume preserves position.
        sim.play_or_pause(&parsed, 20.1);
        assert!(!sim.playing);
        sim.play_or_pause(&parsed, 21.0);
        assert!(sim.playing);
        assert!((sim.position_s.unwrap() - 0.5).abs() < 1e-9);

        // Advance past the end clamps and stops automatically.
        sim.speed = 10.0;
        assert!(!sim.advance(&parsed, 21.2));
        assert!(!sim.playing);
        assert!((sim.position_s.unwrap() - 1.2).abs() < 1e-9);
    }

    #[test]
    fn simulation_step_forward_back_and_pass_filter_split_overlay() {
        let doc = laser_and_score();
        let parsed = stencilcraft_gcode::preview::parse(
            "; operation cut (cut)\n\
             ; 400 power, 2 passes\n\
             G0 X0 Y0\n\
             M3 S200 ; pass 1 of 2\n\
             G1 X10 Y0 F600\n\
             M5\n\
             G0 X0 Y5\n\
             M3 S400 ; pass 2 of 2\n\
             G1 X10 Y5 F600\n\
             M5\n",
        )
        .unwrap();
        let mut sim = CutSimulationState::default();
        let colours = vec![(1, egui::Color32::from_rgb(0xff, 0x00, 0x00))];

        sim.step_by(&parsed, 0);
        assert!(sim.position_s.is_some());
        sim.set_pass_filter(Some(2));
        sim.step_by(&parsed, 1);
        let overlay = build_simulation_overlay(&doc, &parsed, &mut sim, &colours, 0.2);
        assert!(overlay.head.is_some());
        assert_eq!(overlay.remaining_cuts.len(), 1);
        assert!(overlay.completed_cuts.is_empty());
        assert_eq!(overlay.travel_segments.len(), 1);

        sim.step_by(&parsed, 1);
        let overlay_end = build_simulation_overlay(&doc, &parsed, &mut sim, &colours, 0.2);
        assert_eq!(overlay_end.completed_cuts.len(), 1);
        assert!(overlay_end.remaining_cuts.is_empty());
    }

    #[test]
    fn simulation_state_resets_playback_on_document_edit_but_keeps_show_travel_and_speed() {
        let mut sim = CutSimulationState {
            playing: true,
            position_s: Some(1.5),
            speed: 10.0,
            show_travel: false,
            pass_filter: Some(3),
            ..CutSimulationState::default()
        };
        sim.reset_for_new_preview(2);
        assert!(!sim.playing);
        assert_eq!(sim.position_s, None);
        assert_eq!(sim.pass_filter, None);
        assert!(!sim.show_travel);
        assert_eq!(sim.speed, 10.0);
    }

    #[test]
    fn simulation_panel_renders_stats_controls_and_extents_warning_with_craft_ui() {
        use egui_kittest::{Harness, kittest::Queryable as _};
        let parsed = stencilcraft_gcode::preview::parse(
            "; operation cut (cut)\n\
             ; 400 power, 2 passes\n\
             G0 X10 Y0\n\
             M3 S200 ; pass 1 of 2\n\
             G1 X120 Y0 F600\n\
             M5\n\
             G0 X10 Y0\n\
             M3 S400 ; pass 2 of 2\n\
             G1 X120 Y0 F600\n\
             M5\n",
        )
        .unwrap();
        let sim = CutSimulationState::default();
        let mut h = Harness::builder()
            .with_size([360.0, 520.0])
            .with_context_setup(|ctx| crate::framework::install_headless(ctx).unwrap())
            .build_ui_state(
                move |ui, sim: &mut CutSimulationState| {
                    show_simulation_section(ui, &parsed, sim, Some((100.0, 100.0)), 1.0);
                },
                sim,
            );
        h.run_steps(4);
        assert!(h.query_by_label_contains("Est. time").is_some());
        assert!(
            h.query_by_label_contains("Emitted cuts extend outside the design sheet.")
                .is_some()
        );
        assert!(h.query_by_label_contains("Show travel moves").is_some());
        assert!(
            h.query_by_role_and_label(egui::accesskit::Role::Button, "Play")
                .is_some()
        );
    }

    #[test]
    fn gcode_preview_panel_scrolls_and_renders_cleanly_across_widths() {
        use egui::accesskit::Role;
        use egui_kittest::{Harness, kittest::Queryable as _};
        let path = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../examples/starter.stencilcraft"
        );
        let doc = stencilcraft_doc::load_from(path).expect("starter document");
        let mut app = StencilApp::new(None);
        app.engine.doc = doc;
        app.refresh_gcode_preview_now();
        app.gcode_preview_cache.settle();

        for size in [[240.0, 360.0], [420.0, 600.0]] {
            let mut h = Harness::builder()
                .with_size(size)
                .with_context_setup(|ctx| crate::framework::install_headless(ctx).unwrap())
                .build_ui_state(|ui, app| app.gcode_preview_panel(ui), app);
            h.run_steps(4);
            assert!(
                h.query_by_role_and_label(Role::Heading, "Simulation")
                    .is_some()
            );
            assert!(
                h.query_by_role_and_label(Role::Heading, "Operations")
                    .is_some()
            );
            assert!(
                h.query_by_role_and_label(Role::Heading, "G-code lines")
                    .is_some()
            );
            assert!(
                h.query_by_role_and_label(Role::Slider, "Canvas dim")
                    .is_some()
            );
            assert!(
                h.query_all_by_label_contains("Laser (Line)").count() >= 1,
                "Laser (Line) row visible"
            );
            app = h.into_state();
        }
    }

    #[test]
    fn simulation_steps_direction_aware_across_mid_move_positions_and_keeps_next_enabled() {
        use egui::accesskit::Role;
        use egui_kittest::{Harness, kittest::NodeT as _, kittest::Queryable as _};
        let parsed = stencilcraft_gcode::preview::parse(
            "; operation cut (cut)\nG0 X10 Y0\nM3 S500\nG1 X20 Y0 F600\nM5\n",
        )
        .unwrap();
        // Move 0: travel 0.2 s; Move 1: cut 1.0 s; total 1.2 s.
        let mut sim = CutSimulationState {
            position_s: Some(0.1),
            ..CutSimulationState::default()
        };
        sim.step_by(&parsed, 1);
        assert!(
            (sim.position_s.unwrap() - 0.2).abs() < 1e-9,
            "forward from 0.1 s should hit endpoint 0.2 s"
        );
        sim.position_s = Some(0.1);
        sim.step_by(&parsed, -1);
        assert!(
            (sim.position_s.unwrap() - 0.0).abs() < 1e-9,
            "backward from 0.1 s should return to 0.0 s"
        );

        sim.position_s = Some(0.7);
        sim.step_by(&parsed, 1);
        assert!(
            (sim.position_s.unwrap() - 1.2).abs() < 1e-9,
            "forward from 0.7 s should finish at 1.2 s"
        );
        sim.position_s = Some(0.7);
        sim.step_by(&parsed, -1);
        assert!(
            (sim.position_s.unwrap() - 0.2).abs() < 1e-9,
            "backward from 0.7 s should return to 0.2 s"
        );

        let mid_last = CutSimulationState {
            position_s: Some(0.7),
            ..CutSimulationState::default()
        };
        let mut h = Harness::builder()
            .with_size([360.0, 520.0])
            .with_context_setup(|ctx| crate::framework::install_headless(ctx).unwrap())
            .build_ui_state(
                move |ui, sim: &mut CutSimulationState| {
                    show_simulation_section(ui, &parsed, sim, Some((100.0, 100.0)), 1.0);
                },
                mid_last,
            );
        h.run_steps(4);
        let next = h.get_by_role_and_label(Role::Button, "Next");
        assert!(
            !next.accesskit_node().is_disabled(),
            "Next stays enabled while mid-way through the last move"
        );
    }

    #[test]
    fn simulation_overlay_is_cached_until_state_changes() {
        let doc = laser_and_score();
        let parsed = stencilcraft_gcode::preview::parse(
            "; operation cut (cut)\nG0 X10 Y0\nM3 S500\nG1 X20 Y0 F600\nM5\n",
        )
        .unwrap();
        let colours = vec![(1, egui::Color32::from_rgb(0xff, 0x00, 0x00))];
        let mut sim = CutSimulationState {
            position_s: Some(0.5),
            ..CutSimulationState::default()
        };

        let _ = sim.simulation_overlay(&doc, &parsed, &colours, 0.2);
        assert_eq!(sim.overlay_builds, 1);
        let _ = sim.simulation_overlay(&doc, &parsed, &colours, 0.2);
        assert_eq!(sim.overlay_builds, 1, "unchanged frame reuses cache");

        sim.show_travel = false;
        let _ = sim.simulation_overlay(&doc, &parsed, &colours, 0.2);
        assert_eq!(sim.overlay_builds, 2, "toggling travel rebuilds cache");

        sim.position_s = Some(0.8);
        let _ = sim.simulation_overlay(&doc, &parsed, &colours, 0.2);
        assert_eq!(sim.overlay_builds, 3, "scrubbing rebuilds cache");
    }

    #[test]
    fn simulation_overlay_stays_bounded_on_dense_raster_without_aliasing() {
        use stencilcraft_gcode::preview::{OperationPreview, PreviewMove, PreviewPoint};
        let doc = laser_and_score();
        let colours = vec![(1, egui::Color32::from_rgb(0xff, 0x00, 0x00))];
        let mut moves = Vec::with_capacity(100_000);
        for i in 0..50_000usize {
            let y = i as f64 * 0.1;
            moves.push(PreviewMove {
                operation: Some(0),
                pass: 1,
                kind: MoveKind::Travel,
                from: PreviewPoint { x: 0.0, y },
                to: PreviewPoint { x: 2.0, y },
                feed_mm_per_min: None,
                power: None,
            });
            moves.push(PreviewMove {
                operation: Some(0),
                pass: 1,
                kind: MoveKind::Cut,
                from: PreviewPoint { x: 2.0, y },
                to: PreviewPoint { x: 10.0, y },
                feed_mm_per_min: Some(1000.0),
                power: Some(500),
            });
        }
        let parsed = Preview {
            operations: vec![OperationPreview {
                name: "raster".to_string(),
                kind: "engrave".to_string(),
                status: PreviewStatus::Emitted,
                power: Some(500),
                feed: Some(1000.0),
                passes: Some(1),
                paths: Vec::new(),
            }],
            moves,
        };
        let total = parsed
            .timeline(None, DEFAULT_RAPID_MM_PER_MIN)
            .total_time_s();
        let mut sim = CutSimulationState {
            position_s: Some(total * 0.5),
            ..CutSimulationState::default()
        };
        let overlay = build_simulation_overlay(&doc, &parsed, &mut sim, &colours, 0.1);
        let cap = MAX_SIMULATION_MOVES + 2 * SIM_ACTIVE_WINDOW + 4;
        assert!(overlay.head.is_some());
        assert!(!overlay.completed_cuts.is_empty());
        assert!(!overlay.remaining_cuts.is_empty());
        assert!(
            overlay.completed_cuts.len() + overlay.remaining_cuts.len() <= cap,
            "cut paths {} exceeded cap {cap}",
            overlay.completed_cuts.len() + overlay.remaining_cuts.len()
        );
        assert!(
            overlay.travel_segments.len() <= cap,
            "travel segments {} exceeded cap {cap}",
            overlay.travel_segments.len()
        );
    }

    #[test]
    fn simulation_overlay_preserves_small_operation_beside_dense_raster() {
        use stencilcraft_gcode::preview::{OperationPreview, PreviewMove, PreviewPoint};
        let doc = laser_and_score();
        let red = egui::Color32::from_rgb(0xff, 0x00, 0x00);
        let green = egui::Color32::from_rgb(0x00, 0xff, 0x00);
        let colours = vec![(1, red), (2, green)];
        let mut moves = Vec::with_capacity(120_000);
        let push_raster = |out: &mut Vec<PreviewMove>, start_i: usize, count: usize| {
            for offset in 0..count {
                let y = (start_i + offset) as f64 * 0.1;
                out.push(PreviewMove {
                    operation: Some(0),
                    pass: 1,
                    kind: if offset % 2 == 0 {
                        MoveKind::Travel
                    } else {
                        MoveKind::Cut
                    },
                    from: PreviewPoint { x: 0.0, y },
                    to: PreviewPoint { x: 10.0, y },
                    feed_mm_per_min: if offset % 2 == 0 { None } else { Some(1000.0) },
                    power: if offset % 2 == 0 { None } else { Some(500) },
                });
            }
        };
        push_raster(&mut moves, 0, 10_004);
        for k in 0..6usize {
            let x0 = k as f64 * 5.0;
            moves.push(PreviewMove {
                operation: Some(1),
                pass: 1,
                kind: MoveKind::Cut,
                from: PreviewPoint { x: x0, y: 200.0 },
                to: PreviewPoint {
                    x: x0 + 2.0,
                    y: 200.0,
                },
                feed_mm_per_min: Some(800.0),
                power: Some(300),
            });
        }
        push_raster(&mut moves, 10_010, 109_990);

        let parsed = Preview {
            operations: vec![
                OperationPreview {
                    name: "raster".to_string(),
                    kind: "engrave".to_string(),
                    status: PreviewStatus::Emitted,
                    power: Some(500),
                    feed: Some(1000.0),
                    passes: Some(1),
                    paths: Vec::new(),
                },
                OperationPreview {
                    name: "small_cut".to_string(),
                    kind: "cut".to_string(),
                    status: PreviewStatus::Emitted,
                    power: Some(300),
                    feed: Some(800.0),
                    passes: Some(1),
                    paths: Vec::new(),
                },
            ],
            moves,
        };
        let total = parsed
            .timeline(None, DEFAULT_RAPID_MM_PER_MIN)
            .total_time_s();
        let mut sim = CutSimulationState {
            position_s: Some(total),
            ..CutSimulationState::default()
        };
        let overlay = build_simulation_overlay(&doc, &parsed, &mut sim, &colours, 0.1);
        let green_segments: usize = overlay
            .completed_cuts
            .iter()
            .filter(|path| path.colour == green)
            .map(|path| path.points.len().saturating_sub(1))
            .sum();
        assert_eq!(green_segments, 6, "all 6 small-operation cut moves kept");
        let cap = MAX_SIMULATION_MOVES + 2 * SIM_ACTIVE_WINDOW + 4;
        assert!(overlay.completed_cuts.len() + overlay.remaining_cuts.len() <= cap);
        assert!(overlay.travel_segments.len() <= cap);
    }
}
