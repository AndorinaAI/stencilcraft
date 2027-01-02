//! Pure preview of the G-code StencilCraft emits.
//!
//! This is deliberately not a general G-code interpreter. It understands only
//! the dialect [`crate::export_report`] produces: `G21`/`G90`/`G17` setup,
//! `G0` rapids, `G1` cuts, `M3`/`M4`/`M5` laser control, `S` power and `F`
//! feed, plus the `; operation …` and pass comments. Every other command is
//! ignored by design. Arcs, other units and relative moves are rejected
//! explicitly instead of guessed at.

/// Default rapid travel speed assumed when `G0` moves carry no feed rate (mm/min).
pub const DEFAULT_RAPID_MM_PER_MIN: f64 = 3000.0;

/// Default cutting feed rate assumed when a `G1` move appears without a prior `F` word (mm/min).
pub const DEFAULT_CUT_FEED_MM_PER_MIN: f64 = 1000.0;

const MIN_MOVE_MM: f64 = 1e-9;

/// Parsed preview of one G-code program.
#[derive(Debug, Clone, PartialEq)]
pub struct Preview {
    /// Operations in emission order.
    pub operations: Vec<OperationPreview>,
    /// All non-zero-length moves in exact emission order (travel and cut), preserving
    /// pass number, feed rate and power for animation, ordering, travel display and timing.
    pub moves: Vec<PreviewMove>,
}

/// Whether a preview move travels with the tool off or cuts/burns.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MoveKind {
    /// Rapid move (`G0`) or zero-power feed move (`G1 S0` overscan).
    Travel,
    /// Powered feed move (`G1` with non-zero power).
    Cut,
}

/// One ordered segment emitted by the program, in millimetres.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PreviewMove {
    /// Index into [`Preview::operations`], or `None` for program-level travel (such as the
    /// footer return to origin or rapids emitted after a skipped operation).
    pub operation: Option<usize>,
    /// 1-based pass number within the operation.
    pub pass: u32,
    /// Whether this segment travels or cuts.
    pub kind: MoveKind,
    /// Segment start in millimetres.
    pub from: PreviewPoint,
    /// Segment end in millimetres.
    pub to: PreviewPoint,
    /// Effective feed rate in mm/min (`None` for bare `G0` rapids).
    pub feed_mm_per_min: Option<f64>,
    /// Effective `S` power, if known.
    pub power: Option<u32>,
}

impl PreviewMove {
    /// Euclidean segment length in millimetres, or `0.0` for non-finite coordinates.
    pub fn length_mm(&self) -> f64 {
        let len = (self.to.x - self.from.x).hypot(self.to.y - self.from.y);
        if len.is_finite() { len } else { 0.0 }
    }

    /// Estimated duration of this move in seconds using `rapid_mm_per_min` for bare `G0` moves.
    pub fn duration_s(&self, rapid_mm_per_min: f64) -> f64 {
        let rapid = sanitize_positive(rapid_mm_per_min, DEFAULT_RAPID_MM_PER_MIN);
        let feed = match self.kind {
            MoveKind::Cut => self
                .feed_mm_per_min
                .filter(|f| f.is_finite() && *f > 0.0)
                .unwrap_or(DEFAULT_CUT_FEED_MM_PER_MIN),
            MoveKind::Travel => self
                .feed_mm_per_min
                .filter(|f| f.is_finite() && *f > 0.0)
                .unwrap_or(rapid),
        };
        let seconds = self.length_mm() / feed * 60.0;
        if seconds.is_finite() { seconds } else { 0.0 }
    }
}

/// Axis-aligned bounds of emitted cut moves, in millimetres.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PreviewExtents {
    pub min_x: f64,
    pub min_y: f64,
    pub max_x: f64,
    pub max_y: f64,
}

impl PreviewExtents {
    /// Width in millimetres.
    pub fn width_mm(&self) -> f64 {
        (self.max_x - self.min_x).max(0.0)
    }

    /// Height in millimetres.
    pub fn height_mm(&self) -> f64 {
        (self.max_y - self.min_y).max(0.0)
    }

    /// Whether the bounds extend outside `[0, width_mm] x [0, height_mm]`.
    pub fn exceeds_bounds(&self, width_mm: f64, height_mm: f64) -> bool {
        if !(width_mm.is_finite() && width_mm > 0.0 && height_mm.is_finite() && height_mm > 0.0) {
            return false;
        }
        const EPS: f64 = 1e-6;
        self.min_x < -EPS
            || self.min_y < -EPS
            || self.max_x > width_mm + EPS
            || self.max_y > height_mm + EPS
    }

    fn include(&mut self, point: PreviewPoint) {
        if !(point.x.is_finite() && point.y.is_finite()) {
            return;
        }
        self.min_x = self.min_x.min(point.x);
        self.min_y = self.min_y.min(point.y);
        self.max_x = self.max_x.max(point.x);
        self.max_y = self.max_y.max(point.y);
    }
}

/// Per-operation distance and timing totals.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct OperationStats {
    pub operation: usize,
    pub cut_length_mm: f64,
    pub travel_length_mm: f64,
    pub cut_time_s: f64,
    pub travel_time_s: f64,
    pub passes: u32,
    pub move_count: usize,
}

impl OperationStats {
    /// Combined cut and travel duration in seconds.
    pub fn total_time_s(&self) -> f64 {
        self.cut_time_s + self.travel_time_s
    }
}

/// Aggregate distance, timing, pass count and cut extents for a preview.
#[derive(Debug, Clone, PartialEq)]
pub struct PreviewStats {
    pub cut_length_mm: f64,
    pub travel_length_mm: f64,
    pub cut_time_s: f64,
    pub travel_time_s: f64,
    pub total_time_s: f64,
    pub max_pass: u32,
    pub move_count: usize,
    pub cut_extents: Option<PreviewExtents>,
    pub operations: Vec<OperationStats>,
}

/// Sampled tool-head state along a [`PreviewTimeline`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SimulationSample {
    /// Interpolated head position in millimetres.
    pub head: PreviewPoint,
    /// Index into [`Preview::moves`].
    pub active_move: usize,
    /// Index into [`PreviewTimeline::indices`].
    pub timeline_index: usize,
    /// Index into [`Preview::operations`], or `None` for program-level travel.
    pub active_operation: Option<usize>,
    /// 1-based pass number of the active move.
    pub active_pass: u32,
    /// Whether the active move is cutting or travelling.
    pub active_kind: MoveKind,
    /// Effective feed rate of the active move in mm/min, if any.
    pub active_feed_mm_per_min: Option<f64>,
    /// Effective power of the active move, if any.
    pub active_power: Option<u32>,
    /// Progress within the active move (`0.0..=1.0`).
    pub move_fraction: f64,
    /// Clamped elapsed time in seconds.
    pub elapsed_s: f64,
    /// Total duration of the timeline in seconds.
    pub total_time_s: f64,
}

/// Cumulative-time index over a filtered subset of [`Preview::moves`].
#[derive(Debug, Clone, PartialEq)]
pub struct PreviewTimeline {
    indices: Vec<usize>,
    cum_time_s: Vec<f64>,
    total_time_s: f64,
}

impl PreviewTimeline {
    /// Number of moves in this timeline.
    pub fn len(&self) -> usize {
        self.indices.len()
    }

    /// Whether this timeline contains no moves.
    pub fn is_empty(&self) -> bool {
        self.indices.is_empty()
    }

    /// Total estimated duration in seconds.
    pub fn total_time_s(&self) -> f64 {
        self.total_time_s
    }

    /// Ordered indices into [`Preview::moves`].
    pub fn indices(&self) -> &[usize] {
        &self.indices
    }

    /// Elapsed time at the end of `step` (0-based start at `0`, `len` at end).
    pub fn time_at_step(&self, step: usize) -> f64 {
        if step == 0 || self.cum_time_s.is_empty() {
            return 0.0;
        }
        let idx = step.min(self.cum_time_s.len()) - 1;
        self.cum_time_s[idx]
    }

    /// Number of moves whose end time is at or before `elapsed_s` (`0..=len`).
    pub fn completed_steps(&self, elapsed_s: f64) -> usize {
        if self.indices.is_empty() || !elapsed_s.is_finite() || elapsed_s <= 0.0 {
            return 0;
        }
        let eps = 1e-9 * self.total_time_s.max(1.0);
        if elapsed_s + eps >= self.total_time_s {
            return self.indices.len();
        }
        self.cum_time_s.partition_point(|&t| t <= elapsed_s + eps)
    }

    /// 1-based step index reached at `elapsed_s` (`0` at start, `len` at or past end).
    pub fn step_at_time(&self, elapsed_s: f64) -> usize {
        if self.indices.is_empty() || !elapsed_s.is_finite() || elapsed_s <= 0.0 {
            return 0;
        }
        if elapsed_s >= self.total_time_s {
            return self.indices.len();
        }
        let idx = self.cum_time_s.partition_point(|&t| t < elapsed_s);
        (idx + 1).min(self.indices.len())
    }

    /// Sample the tool head and active move at `elapsed_s` using binary search (`O(log N)`).
    pub fn sample_at_time(
        &self,
        moves: &[PreviewMove],
        elapsed_s: f64,
    ) -> Option<SimulationSample> {
        let len = self.indices.len();
        if len == 0 {
            return None;
        }
        let clamped = if elapsed_s.is_finite() {
            elapsed_s.clamp(0.0, self.total_time_s)
        } else {
            0.0
        };
        let tl_idx = if clamped <= 0.0 {
            0
        } else if clamped >= self.total_time_s {
            len - 1
        } else {
            self.cum_time_s
                .partition_point(|&t| t < clamped)
                .min(len - 1)
        };
        let move_idx = self.indices[tl_idx];
        let mv = moves.get(move_idx)?;
        let start_t = if tl_idx == 0 {
            0.0
        } else {
            self.cum_time_s[tl_idx - 1]
        };
        let end_t = self.cum_time_s[tl_idx];
        let seg_dt = end_t - start_t;
        let fraction = if clamped <= start_t {
            0.0
        } else if clamped >= end_t || seg_dt <= 0.0 {
            1.0
        } else {
            ((clamped - start_t) / seg_dt).clamp(0.0, 1.0)
        };
        let head = PreviewPoint {
            x: mv.from.x + (mv.to.x - mv.from.x) * fraction,
            y: mv.from.y + (mv.to.y - mv.from.y) * fraction,
        };
        Some(SimulationSample {
            head,
            active_move: move_idx,
            timeline_index: tl_idx,
            active_operation: mv.operation,
            active_pass: mv.pass,
            active_kind: mv.kind,
            active_feed_mm_per_min: mv.feed_mm_per_min,
            active_power: mv.power,
            move_fraction: fraction,
            elapsed_s: clamped,
            total_time_s: self.total_time_s,
        })
    }
}

fn sanitize_positive(value: f64, fallback: f64) -> f64 {
    if value.is_finite() && value > 0.0 {
        value
    } else {
        fallback
    }
}

/// One operation's emitted geometry and effective settings.
#[derive(Debug, Clone, PartialEq)]
pub struct OperationPreview {
    /// Operation name taken from its `; operation …` comment.
    pub name: String,
    /// Kind text taken from its `; operation …` comment.
    pub kind: String,
    /// Whether the operation emits or why it was skipped.
    pub status: PreviewStatus,
    /// Last effective `S` power, or `None` for a skipped operation.
    pub power: Option<u32>,
    /// Effective `F` feed in mm/min, or `None` when the program never set one.
    pub feed: Option<f64>,
    /// Effective passes, or `None` for a skipped operation.
    pub passes: Option<u32>,
    /// Emitted cut paths; empty for a skipped operation.
    pub paths: Vec<PreviewPath>,
}

/// Whether an operation emits or why the writer skipped it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PreviewStatus {
    /// The operation produced cut paths.
    Emitted,
    /// The operation ran but wrote no path: the string says why (an open Fill path, no
    /// image to raster, a zero-length member). Power, feed and passes stay reported.
    Empty(String),
    /// The operation was not run at all; the string is the writer's reason.
    Skipped(String),
}

/// One emitted cut path in millimetres.
#[derive(Debug, Clone, PartialEq)]
pub struct PreviewPath {
    /// Points in emission order.
    pub points: Vec<PreviewPoint>,
    /// Whether the last point is within 0.001 mm of the first.
    pub closed: bool,
}

/// A point in millimetres.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct PreviewPoint {
    /// X coordinate.
    pub x: f64,
    /// Y coordinate.
    pub y: f64,
}

/// Why the program could not be previewed.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum PreviewError {
    /// The writer does not emit arcs, so the parser will not guess at one.
    #[error("line {line}: G2/G3 arcs are not supported")]
    UnsupportedArc {
        /// 1-based line number.
        line: usize,
    },
    /// The program asks for a unit or coordinate mode the writer never emits.
    #[error("line {line}: {mode} is not supported")]
    UnsupportedMode {
        /// 1-based line number.
        line: usize,
        /// The offending command.
        mode: String,
    },
    /// A coordinate or code word was malformed or not finite.
    #[error("line {line}: bad number in {word}")]
    BadNumber {
        /// 1-based line number.
        line: usize,
        /// The offending token.
        word: String,
    },
    /// A cut move appeared before any operation header.
    #[error("line {line}: cut move before the first operation")]
    MissingOperation {
        /// 1-based line number.
        line: usize,
    },
}

impl Preview {
    /// One stable summary line per operation, starting with `preview: `.
    ///
    /// The format is pinned by the CLI test and reused by the desktop panel.
    pub fn summary(&self) -> Vec<String> {
        self.operations
            .iter()
            .map(OperationPreview::summary_line)
            .collect()
    }

    /// Build a cumulative-time timeline over all moves (or only moves in `pass_filter`).
    pub fn timeline(&self, pass_filter: Option<u32>, rapid_mm_per_min: f64) -> PreviewTimeline {
        let rapid = sanitize_positive(rapid_mm_per_min, DEFAULT_RAPID_MM_PER_MIN);
        let mut indices = Vec::new();
        let mut cum_time_s = Vec::new();
        let mut total = 0.0;
        for (idx, mv) in self.moves.iter().enumerate() {
            if let Some(target_pass) = pass_filter
                && mv.pass != target_pass
            {
                continue;
            }
            let dt = mv.duration_s(rapid);
            total += dt;
            indices.push(idx);
            cum_time_s.push(total);
        }
        PreviewTimeline {
            indices,
            cum_time_s,
            total_time_s: total,
        }
    }

    /// Compute aggregate and per-operation lengths, estimated times, pass count and cut extents.
    pub fn stats(&self, pass_filter: Option<u32>, rapid_mm_per_min: f64) -> PreviewStats {
        let rapid = sanitize_positive(rapid_mm_per_min, DEFAULT_RAPID_MM_PER_MIN);
        let mut operations: Vec<OperationStats> = (0..self.operations.len())
            .map(|operation| OperationStats {
                operation,
                ..OperationStats::default()
            })
            .collect();
        let mut cut_length_mm = 0.0;
        let mut travel_length_mm = 0.0;
        let mut cut_time_s = 0.0;
        let mut travel_time_s = 0.0;
        let mut max_pass = 0u32;
        let mut move_count = 0usize;
        let mut cut_extents: Option<PreviewExtents> = None;

        for mv in &self.moves {
            max_pass = max_pass.max(mv.pass);
            if let Some(target_pass) = pass_filter
                && mv.pass != target_pass
            {
                continue;
            }
            let len = mv.length_mm();
            let dt = mv.duration_s(rapid);
            move_count += 1;
            let op_stats = mv.operation.and_then(|idx| operations.get_mut(idx));
            if let Some(stats) = op_stats {
                stats.move_count += 1;
                stats.passes = stats.passes.max(mv.pass);
            }
            match mv.kind {
                MoveKind::Cut => {
                    cut_length_mm += len;
                    cut_time_s += dt;
                    if let Some(stats) = mv.operation.and_then(|idx| operations.get_mut(idx)) {
                        stats.cut_length_mm += len;
                        stats.cut_time_s += dt;
                    }
                    match &mut cut_extents {
                        Some(extents) => {
                            extents.include(mv.from);
                            extents.include(mv.to);
                        }
                        None if mv.from.x.is_finite() && mv.from.y.is_finite() => {
                            let mut extents = PreviewExtents {
                                min_x: mv.from.x,
                                min_y: mv.from.y,
                                max_x: mv.from.x,
                                max_y: mv.from.y,
                            };
                            extents.include(mv.to);
                            cut_extents = Some(extents);
                        }
                        None => {}
                    }
                }
                MoveKind::Travel => {
                    travel_length_mm += len;
                    travel_time_s += dt;
                    if let Some(stats) = mv.operation.and_then(|idx| operations.get_mut(idx)) {
                        stats.travel_length_mm += len;
                        stats.travel_time_s += dt;
                    }
                }
            }
        }
        PreviewStats {
            cut_length_mm,
            travel_length_mm,
            cut_time_s,
            travel_time_s,
            total_time_s: cut_time_s + travel_time_s,
            max_pass,
            move_count,
            cut_extents,
            operations,
        }
    }
}

impl OperationPreview {
    fn summary_line(&self) -> String {
        let status = match &self.status {
            PreviewStatus::Emitted => "emitted".to_string(),
            PreviewStatus::Empty(reason) => format!("empty: {reason}"),
            PreviewStatus::Skipped(reason) => format!("skipped: {reason}"),
        };
        format!(
            "preview: {} ({}) {} power {} feed {} passes {} paths {}",
            self.name,
            self.kind,
            status,
            self.power
                .map_or_else(|| "-".to_string(), |value| value.to_string()),
            self.feed
                .map_or_else(|| "-".to_string(), |value| format!("{value}")),
            self.passes
                .map_or_else(|| "-".to_string(), |value| value.to_string()),
            self.paths.len()
        )
    }
}

/// Parse the G-code dialect [`crate::export_report`] emits.
pub fn parse(text: &str) -> Result<Preview, PreviewError> {
    parse_with_warnings(text, &[])
}

/// Parse the program together with the export's warnings, so an operation that ran but
/// wrote nothing shows the writer's reason instead of a blank status.
pub fn parse_with_warnings(text: &str, warnings: &[String]) -> Result<Preview, PreviewError> {
    let mut state = State::default();
    for (index, raw) in text.lines().enumerate() {
        let line = index + 1;
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            continue;
        }
        let (code, comment) = split_comment(trimmed);
        if code.is_empty() {
            if let Some(comment) = comment {
                state.comment(comment);
            }
            continue;
        }
        state.code(code, comment, line)?;
    }
    state.finish();
    for warning in warnings {
        state.operation_warning(warning);
    }
    Ok(Preview {
        operations: state.operations,
        moves: state.moves,
    })
}

struct State {
    operations: Vec<OperationPreview>,
    moves: Vec<PreviewMove>,
    current: Option<usize>,
    current_pass: u32,
    pending_travel_start: Option<usize>,
    saw_explicit_pass: bool,
    op_stroke_start: Option<usize>,
    op_strokes: Vec<std::ops::Range<usize>>,
    active_feed: Option<f64>,
    active_power: Option<u32>,
    position: PreviewPoint,
    path: Option<Vec<PreviewPoint>>,
    /// Paths already kept, per operation, by position. The writer retraces a
    /// contour once per pass, and a retrace that coincides in space is one line
    /// in the preview. When passes differ in height or focus, that value must
    /// join this key so they stay separate paths.
    seen: std::collections::HashSet<(usize, Vec<(u64, u64)>)>,
    /// Whether the current operation emitted a move of its own since its header: the writer
    /// opens an operation and then names it again to skip it, with no move between.
    ran: bool,
    /// Whether the current operation wrote a burn path of its own since its header.
    wrote: bool,
}

impl Default for State {
    fn default() -> Self {
        Self {
            operations: Vec::new(),
            moves: Vec::new(),
            current: None,
            current_pass: 1,
            pending_travel_start: None,
            saw_explicit_pass: false,
            op_stroke_start: None,
            op_strokes: Vec::new(),
            active_feed: None,
            active_power: None,
            position: PreviewPoint::default(),
            path: None,
            seen: std::collections::HashSet::new(),
            ran: false,
            wrote: false,
        }
    }
}

impl State {
    fn comment(&mut self, comment: &str) {
        if let Some(rest) = comment.strip_prefix("operation ") {
            self.header(rest);
        } else if comment == "(operation hidden, skipped)" {
            // The writer names a hidden operation twice; the second comment closes it.
            self.hidden();
        } else if comment == "tool off" {
            self.settle();
        } else if let Some(rest) = comment.strip_prefix("pass ") {
            self.pass_comment(rest);
        } else if let Some((power, passes)) = power_comment(comment)
            && let Some(op) = self.current_op_mut()
        {
            op.power = Some(power);
            op.passes = Some(passes);
        }
    }

    fn header(&mut self, rest: &str) {
        self.settle();
        let (name, kind, skip) = split_header(rest);
        if let Some(reason) = skip {
            if let Some(index) = self.current {
                // The writer opens an operation and then names it again to skip it: the
                // header just pushed and no move of its own has followed. That pair is one
                // operation, and whatever paths it already carries are the previous
                // operation's (an Unchanged program repeats them).
                let pair = {
                    let op = &self.operations[index];
                    op.name == name && op.kind == kind && !self.ran
                };
                if pair {
                    self.begin();
                    self.moves.retain(|mv| mv.operation != Some(index));
                    let op = &mut self.operations[index];
                    op.paths.clear();
                    op.status = PreviewStatus::Skipped(reason);
                    op.power = None;
                    op.feed = None;
                    op.passes = None;
                    return;
                }
            }
            self.push(name, kind, PreviewStatus::Skipped(reason));
            return;
        }
        self.push(name, kind, PreviewStatus::Emitted);
    }

    fn push(&mut self, name: String, kind: String, status: PreviewStatus) {
        self.begin();
        self.operations.push(OperationPreview {
            name,
            kind,
            status,
            power: None,
            feed: None,
            passes: Some(1),
            paths: Vec::new(),
        });
        self.current = Some(self.operations.len() - 1);
    }

    /// A new operation's program starts here: nothing of it has run or written yet.
    fn begin(&mut self) {
        self.ran = false;
        self.wrote = false;
        self.current_pass = 1;
        self.pending_travel_start = None;
        self.saw_explicit_pass = false;
        self.op_stroke_start = None;
        self.op_strokes.clear();
        self.active_power = None;
    }

    fn hidden(&mut self) {
        self.settle();
        if let Some(index) = self.current {
            let op = &mut self.operations[index];
            if matches!(op.status, PreviewStatus::Emitted | PreviewStatus::Empty(_)) {
                op.status = PreviewStatus::Skipped("hidden".to_string());
                op.power = None;
                op.feed = None;
                op.passes = None;
                self.moves.retain(|mv| mv.operation != Some(index));
                self.pending_travel_start = None;
                self.op_stroke_start = None;
                self.op_strokes.clear();
            }
        }
    }

    fn pass_comment(&mut self, rest: &str) {
        let mut parts = rest.split_whitespace();
        let pass = parts.next().and_then(|value| value.parse::<u32>().ok());
        if parts.next() != Some("of") {
            return;
        }
        let passes = parts.next().and_then(|value| value.parse::<u32>().ok());
        self.saw_explicit_pass = true;
        if let Some(pass) = pass {
            self.current_pass = pass.max(1);
            if let Some(start) = self.pending_travel_start
                && let Some(op_idx) = self.current
                && let Some(tail) = self.moves.get_mut(start..)
            {
                for mv in tail {
                    if mv.operation == Some(op_idx) {
                        mv.pass = self.current_pass;
                    }
                }
            }
        }
        if let Some(passes) = passes
            && let Some(op) = self.current_op_mut()
        {
            op.passes = Some(passes);
        }
    }

    fn code(&mut self, code: &str, comment: Option<&str>, line: usize) -> Result<(), PreviewError> {
        if comment == Some("tool off") {
            // The program's final tool-off closes the last operation.
            self.settle();
            return Ok(());
        }
        let mut g = None;
        let mut m = None;
        let mut x = None;
        let mut y = None;
        let mut s = None;
        let mut f = None;
        for token in code.split_whitespace() {
            let upper = token.to_ascii_uppercase();
            if let Some(rest) = upper.strip_prefix('G') {
                let code = parse_code(rest, line, token)?;
                match code {
                    2 | 3 => return Err(PreviewError::UnsupportedArc { line }),
                    20 | 91 => {
                        return Err(PreviewError::UnsupportedMode {
                            line,
                            mode: format!("G{code}"),
                        });
                    }
                    _ => {}
                }
                g = Some(code);
            } else if let Some(rest) = upper.strip_prefix('M') {
                m = Some(parse_code(rest, line, token)?);
            } else if let Some(rest) = upper.strip_prefix('X') {
                x = Some(parse_number(rest, line, token)?);
            } else if let Some(rest) = upper.strip_prefix('Y') {
                y = Some(parse_number(rest, line, token)?);
            } else if let Some(rest) = upper.strip_prefix('S') {
                s = Some(parse_code(rest, line, token)?);
            } else if let Some(rest) = upper.strip_prefix('F') {
                f = Some(parse_number(rest, line, token)?);
            }
        }
        // Apply modal feed before handling `G1` so inline `F` values belong to that move.
        if let Some(feed) = f {
            self.active_feed = Some(feed);
            if let Some(op) = self.current_op_mut() {
                op.feed = Some(feed);
            }
        }
        if let Some(g) = g {
            match g {
                0 => {
                    self.ran = true;
                    self.finish_path();
                    let next = PreviewPoint {
                        x: x.unwrap_or(self.position.x),
                        y: y.unwrap_or(self.position.y),
                    };
                    let is_return_footer =
                        comment.is_some_and(|c| c.eq_ignore_ascii_case("return to origin"));
                    let op_target = if is_return_footer {
                        None
                    } else {
                        self.current.filter(|&idx| {
                            !matches!(self.operations[idx].status, PreviewStatus::Skipped(_))
                        })
                    };
                    if (next.x - self.position.x).hypot(next.y - self.position.y) > MIN_MOVE_MM
                        && (op_target.is_some() || !self.moves.is_empty())
                    {
                        let pass = if let Some(op_idx) = op_target {
                            if self.pending_travel_start.is_none() {
                                self.pending_travel_start = Some(self.moves.len());
                            }
                            if self.op_stroke_start.is_none() {
                                self.op_stroke_start = Some(self.moves.len());
                            }
                            let _ = op_idx;
                            self.current_pass
                        } else {
                            0
                        };
                        self.moves.push(PreviewMove {
                            operation: op_target,
                            pass,
                            kind: MoveKind::Travel,
                            from: self.position,
                            to: next,
                            feed_mm_per_min: None,
                            power: None,
                        });
                    }
                    self.position = next;
                }
                1 => {
                    self.ran = true;
                    self.cut(x, y, s, line)?;
                }
                _ => {}
            }
        }
        if let Some(m) = m {
            match m {
                3 | 4 => self.beam(s, comment),
                5 => {
                    self.wrote |= self.finish_path();
                    self.pending_travel_start = None;
                    if let Some(start) = self.op_stroke_start.take()
                        && start < self.moves.len()
                    {
                        self.op_strokes.push(start..self.moves.len());
                    }
                }
                _ => {}
            }
        }
        if let Some(power) = s {
            self.active_power = Some(power);
            if let Some(op) = self.current_op_mut() {
                op.power = Some(power);
            }
        }
        Ok(())
    }

    fn beam(&mut self, power: Option<u32>, comment: Option<&str>) {
        if let Some(power) = power {
            self.active_power = Some(power);
            if let Some(op) = self.current_op_mut() {
                op.power = Some(power);
            }
        }
        if let Some(rest) = comment.and_then(|value| value.strip_prefix("pass ")) {
            self.pass_comment(rest);
        }
    }

    fn cut(
        &mut self,
        x: Option<f64>,
        y: Option<f64>,
        power: Option<u32>,
        line: usize,
    ) -> Result<(), PreviewError> {
        if self.current.is_none() {
            return Err(PreviewError::MissingOperation { line });
        }
        let point = PreviewPoint {
            x: x.unwrap_or(self.position.x),
            y: y.unwrap_or(self.position.y),
        };
        let dist = (point.x - self.position.x).hypot(point.y - self.position.y);
        let effective_power = power
            .or(self.active_power)
            .or_else(|| self.current_op().and_then(|op| op.power));
        let effective_feed = self
            .active_feed
            .or_else(|| self.current_op().and_then(|op| op.feed));
        if effective_power == Some(0) {
            // A feed move with S0 keeps the head moving with the laser off (an
            // overscan run); it is not a cut path. It still proves this operation ran.
            self.finish_path();
            if dist > MIN_MOVE_MM
                && let Some(op_idx) = self.current
            {
                if self.op_stroke_start.is_none() {
                    self.op_stroke_start = Some(self.moves.len());
                }
                self.moves.push(PreviewMove {
                    operation: Some(op_idx),
                    pass: self.current_pass,
                    kind: MoveKind::Travel,
                    from: self.position,
                    to: point,
                    feed_mm_per_min: effective_feed,
                    power: Some(0),
                });
            }
        } else {
            self.pending_travel_start = None;
            let path = self.path.get_or_insert_with(|| vec![self.position]);
            path.push(point);
            // A burn path of its own: an Unchanged program repeats the previous paths
            // without new moves.
            self.wrote = true;
            if dist > MIN_MOVE_MM
                && let Some(op_idx) = self.current
            {
                if self.op_stroke_start.is_none() {
                    self.op_stroke_start = Some(self.moves.len());
                }
                self.moves.push(PreviewMove {
                    operation: Some(op_idx),
                    pass: self.current_pass,
                    kind: MoveKind::Cut,
                    from: self.position,
                    to: point,
                    feed_mm_per_min: effective_feed,
                    power: effective_power,
                });
            }
        }
        self.position = point;
        Ok(())
    }

    /// Pushes the in-progress path, if it is a real cut. Returns whether one was written.
    fn finish_path(&mut self) -> bool {
        let Some(points) = self.path.take() else {
            return false;
        };
        if points.len() < 2 {
            return false;
        }
        let Some(index) = self.current else {
            return false;
        };
        let first = points[0];
        let closed = points
            .last()
            .is_some_and(|last| (last.x - first.x).hypot(last.y - first.y) <= 0.001);
        let op = &mut self.operations[index];
        if matches!(op.status, PreviewStatus::Emitted | PreviewStatus::Empty(_)) {
            let key = points
                .iter()
                .map(|p| ((p.x + 0.0).to_bits(), (p.y + 0.0).to_bits()))
                .collect();
            if self.seen.insert((index, key)) {
                op.paths.push(PreviewPath { points, closed });
            }
            return true;
        }
        false
    }

    fn current_op_mut(&mut self) -> Option<&mut OperationPreview> {
        let index = self.current?;
        self.operations.get_mut(index)
    }

    fn current_op(&self) -> Option<&OperationPreview> {
        let index = self.current?;
        self.operations.get(index)
    }

    fn finish(&mut self) {
        self.settle();
    }

    /// Ends the current operation: one that wrote a burn path is emitted, one that ran
    /// without writing a path of its own is empty (one of the scan crate's warnings
    /// `operation <name>: <reason>` later names the reason).
    fn settle(&mut self) {
        let wrote_path = std::mem::take(&mut self.wrote);
        let remainder = self.finish_path();
        let wrote = wrote_path || remainder;
        let Some(index) = self.current else {
            return;
        };
        if let Some(start) = self.op_stroke_start.take()
            && start < self.moves.len()
        {
            self.op_strokes.push(start..self.moves.len());
        }
        let declared_passes = self.operations[index].passes.unwrap_or(1);
        if declared_passes > 1
            && !self.saw_explicit_pass
            && !self.op_strokes.is_empty()
            && !matches!(self.operations[index].status, PreviewStatus::Skipped(_))
        {
            retag_repeated_scan_passes(&mut self.moves, &self.op_strokes, index, declared_passes);
        }
        self.op_strokes.clear();
        self.op_stroke_start = None;
        let op = &mut self.operations[index];
        if wrote {
            op.status = PreviewStatus::Emitted;
        } else if op.paths.is_empty() && !matches!(op.status, PreviewStatus::Skipped(_)) {
            // The operation ran but wrote no burn path of its own. Settling twice (at the
            // final tool-off and again at the end) must not demote one that did write.
            op.status = PreviewStatus::Empty("no path emitted".to_string());
        }
    }

    /// Fills in an empty operation's reason from a writer warning that names it.
    fn operation_warning(&mut self, warning: &str) {
        let Some((name, reason)) = warning
            .strip_prefix("operation ")
            .and_then(|rest| rest.split_once(": "))
        else {
            return;
        };
        let name = name.trim();
        if let Some(op) = self
            .operations
            .iter_mut()
            .rev()
            .find(|op| op.name == name && matches!(op.status, PreviewStatus::Empty(_)))
        {
            op.status = PreviewStatus::Empty(reason.trim().to_string());
        }
    }
}

fn quantize_coord(value: f64) -> i64 {
    if value.is_finite() {
        (value * 10_000.0).round() as i64
    } else {
        0
    }
}

#[derive(PartialEq, Eq, Hash)]
struct StrokeMoveKey {
    from_x: i64,
    from_y: i64,
    to_x: i64,
    to_y: i64,
    is_cut: bool,
}

fn hash_stroke_sig(sig: &[StrokeMoveKey]) -> u64 {
    use std::hash::{Hash as _, Hasher as _};
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    sig.hash(&mut hasher);
    hasher.finish()
}

/// Tag repeated `Writer::scan_line` strokes with 1-based pass numbers when the operation
/// declares `passes > 1` without explicit `; pass N of M` comments. Signatures compare only
/// feed-move geometry (`G1` cut or `G1 S0` overscan) and ignore nonzero power so ramped passes
/// and varying leading `G0` origins still match. Candidate group sizes come from an index of
/// matching signature hashes so rows with more than 256 runs are handled without quadratic scans.
fn retag_repeated_scan_passes(
    moves: &mut [PreviewMove],
    strokes: &[std::ops::Range<usize>],
    op_idx: usize,
    passes: u32,
) {
    let passes = passes as usize;
    if passes < 2 || strokes.len() < passes {
        return;
    }
    let sigs: Vec<Vec<StrokeMoveKey>> = strokes
        .iter()
        .map(|range| {
            moves
                .get(range.clone())
                .into_iter()
                .flatten()
                .filter(|mv| {
                    mv.operation == Some(op_idx)
                        && (mv.kind == MoveKind::Cut || mv.power == Some(0))
                })
                .map(|mv| StrokeMoveKey {
                    from_x: quantize_coord(mv.from.x),
                    from_y: quantize_coord(mv.from.y),
                    to_x: quantize_coord(mv.to.x),
                    to_y: quantize_coord(mv.to.y),
                    is_cut: mv.kind == MoveKind::Cut,
                })
                .collect()
        })
        .collect();
    let hashes: Vec<u64> = sigs.iter().map(|sig| hash_stroke_sig(sig)).collect();
    let mut positions_by_hash: std::collections::HashMap<u64, Vec<usize>> =
        std::collections::HashMap::new();
    for (idx, (sig, &hash)) in sigs.iter().zip(&hashes).enumerate() {
        if !sig.is_empty() {
            positions_by_hash.entry(hash).or_default().push(idx);
        }
    }

    let mut i = 0usize;
    while i < strokes.len() {
        if sigs[i].is_empty() {
            i += 1;
            continue;
        }
        let mut matched = None;
        if let Some(positions) = positions_by_hash.get(&hashes[i]) {
            let start_slot = positions.partition_point(|&pos| pos <= i);
            for &next_pos in &positions[start_slot..] {
                let group = next_pos - i;
                if i.saturating_add(group.saturating_mul(passes)) > strokes.len() {
                    break;
                }
                let ok = (1..passes).all(|p| {
                    (0..group).all(|k| {
                        hashes[i + k] == hashes[i + p * group + k]
                            && sigs[i + k] == sigs[i + p * group + k]
                    })
                });
                if ok {
                    matched = Some(group);
                    break;
                }
            }
        }
        if let Some(group) = matched {
            for p in 0..passes {
                let pass_num = (p + 1) as u32;
                for k in 0..group {
                    let range = strokes[i + p * group + k].clone();
                    if let Some(slice) = moves.get_mut(range) {
                        for mv in slice {
                            if mv.operation == Some(op_idx) {
                                mv.pass = pass_num;
                            }
                        }
                    }
                }
            }
            i += group * passes;
        } else {
            i += 1;
        }
    }
}

fn split_comment(line: &str) -> (&str, Option<&str>) {
    match line.find(';') {
        Some(index) => (line[..index].trim(), Some(line[index + 1..].trim())),
        None => (line, None),
    }
}

/// Split `name (kind)` or `name (kind) skipped: reason`. The writer owns both formats, so the
/// suffix is matched from the right against a known kind word: an operation whose own name
/// contains `) skipped: ` keeps its name instead of being read as a skipped pass.
fn split_header(rest: &str) -> (String, String, Option<String>) {
    // A plain header ends in the `(kind)` group, and a kind is one bare word. Anything else that
    // contains `) skipped: ` is the skip header; the same words inside an operation name stay name.
    let plain = rest.ends_with(')')
        && rest
            .rfind(" (")
            .is_some_and(|i| !rest[i + 2..].contains([' ', ':']));
    let (body, skip) = match rest.rfind(") skipped: ") {
        Some(index) if !plain => (
            &rest[..=index],
            Some(rest[index + ") skipped: ".len()..].to_string()),
        ),
        _ => (rest, None),
    };
    let (name, kind) = match body.rfind(" (") {
        Some(index) if body.ends_with(')') => (&body[..index], &body[index + 2..body.len() - 1]),
        _ => (body, ""),
    };
    (name.to_string(), kind.to_string(), skip)
}

fn power_comment(comment: &str) -> Option<(u32, u32)> {
    let mut parts = comment.split_whitespace();
    let power = parts.next()?.parse::<u32>().ok()?;
    if parts.next()? != "power," {
        return None;
    }
    let passes = parts.next()?.parse::<u32>().ok()?;
    match parts.next()? {
        "passes" | "passes," => Some((power, passes)),
        _ => None,
    }
}

fn parse_code(rest: &str, line: usize, word: &str) -> Result<u32, PreviewError> {
    rest.parse::<u32>().map_err(|_| PreviewError::BadNumber {
        line,
        word: word.to_string(),
    })
}

fn parse_number(rest: &str, line: usize, word: &str) -> Result<f64, PreviewError> {
    let value = rest.parse::<f64>().map_err(|_| PreviewError::BadNumber {
        line,
        word: word.to_string(),
    })?;
    if value.is_finite() {
        Ok(value)
    } else {
        Err(PreviewError::BadNumber {
            line,
            word: word.to_string(),
        })
    }
}
