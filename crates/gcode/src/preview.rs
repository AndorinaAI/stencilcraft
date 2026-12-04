//! Pure preview of the G-code StencilCraft emits.
//!
//! This is deliberately not a general G-code interpreter. It understands only
//! the dialect [`crate::export_report`] produces: `G21`/`G90`/`G17` setup,
//! `G0` rapids, `G1` cuts, `M3`/`M4`/`M5` laser control, `S` power and `F`
//! feed, plus the `; operation …` and pass comments. Every other command is
//! ignored by design. Arcs, other units and relative moves are rejected
//! explicitly instead of guessed at.

/// Parsed preview of one G-code program.
#[derive(Debug, Clone, PartialEq)]
pub struct Preview {
    /// Operations in emission order.
    pub operations: Vec<OperationPreview>,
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
    /// The operation produced nothing; the string is the writer's reason.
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
}

impl OperationPreview {
    fn summary_line(&self) -> String {
        let status = match &self.status {
            PreviewStatus::Emitted => "emitted".to_string(),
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
    Ok(Preview {
        operations: state.operations,
    })
}

#[derive(Default)]
struct State {
    operations: Vec<OperationPreview>,
    current: Option<usize>,
    position: PreviewPoint,
    path: Option<Vec<PreviewPoint>>,
    /// Paths already kept, per operation, by position. The writer retraces a
    /// contour once per pass, and a retrace that coincides in space is one line
    /// in the preview. When passes differ in height or focus, that value must
    /// join this key so they stay separate paths.
    seen: std::collections::HashSet<(usize, Vec<(u64, u64)>)>,
}

impl State {
    fn comment(&mut self, comment: &str) {
        if let Some(rest) = comment.strip_prefix("operation ") {
            self.header(rest);
        } else if comment == "(operation hidden, skipped)" {
            self.hidden();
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
        self.finish_path();
        let (name, kind, skip) = split_header(rest);
        if let Some(reason) = skip {
            if let Some(index) = self.current {
                let same = {
                    let op = &self.operations[index];
                    op.name == name
                        && op.kind == kind
                        && op.paths.is_empty()
                        && op.status == PreviewStatus::Emitted
                };
                if same {
                    let op = &mut self.operations[index];
                    op.status = PreviewStatus::Skipped(reason);
                    op.power = None;
                    op.feed = None;
                    op.passes = None;
                    return;
                }
            }
            self.operations.push(OperationPreview {
                name,
                kind,
                status: PreviewStatus::Skipped(reason),
                power: None,
                feed: None,
                passes: None,
                paths: Vec::new(),
            });
            self.current = Some(self.operations.len() - 1);
            return;
        }
        self.operations.push(OperationPreview {
            name,
            kind,
            status: PreviewStatus::Emitted,
            power: None,
            feed: None,
            passes: Some(1),
            paths: Vec::new(),
        });
        self.current = Some(self.operations.len() - 1);
    }

    fn hidden(&mut self) {
        self.finish_path();
        if let Some(index) = self.current {
            let op = &mut self.operations[index];
            if op.status == PreviewStatus::Emitted {
                op.status = PreviewStatus::Skipped("hidden".to_string());
                op.power = None;
                op.feed = None;
                op.passes = None;
            }
        }
    }

    fn pass_comment(&mut self, rest: &str) {
        let mut parts = rest.split_whitespace();
        let _pass = parts.next().and_then(|value| value.parse::<u32>().ok());
        if parts.next() != Some("of") {
            return;
        }
        if let Some(passes) = parts.next().and_then(|value| value.parse::<u32>().ok())
            && let Some(op) = self.current_op_mut()
        {
            op.passes = Some(passes);
        }
    }

    fn code(&mut self, code: &str, comment: Option<&str>, line: usize) -> Result<(), PreviewError> {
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
        if let Some(g) = g {
            match g {
                0 => {
                    self.finish_path();
                    self.position = PreviewPoint {
                        x: x.unwrap_or(self.position.x),
                        y: y.unwrap_or(self.position.y),
                    };
                }
                1 => self.cut(x, y, s, line)?,
                _ => {}
            }
        }
        if let Some(m) = m {
            match m {
                3 | 4 => self.beam(s, comment),
                5 => self.finish_path(),
                _ => {}
            }
        }
        if let Some(power) = s
            && let Some(op) = self.current_op_mut()
        {
            op.power = Some(power);
        }
        if let Some(feed) = f
            && let Some(op) = self.current_op_mut()
        {
            op.feed = Some(feed);
        }
        Ok(())
    }

    fn beam(&mut self, power: Option<u32>, comment: Option<&str>) {
        if let Some(power) = power
            && let Some(op) = self.current_op_mut()
        {
            op.power = Some(power);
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
        let effective = power.or_else(|| self.current_op().and_then(|op| op.power));
        if effective == Some(0) {
            // A feed move with S0 keeps the head moving with the laser off (an
            // overscan run); it is not a cut path.
            self.finish_path();
        } else {
            let path = self.path.get_or_insert_with(|| vec![self.position]);
            path.push(point);
        }
        self.position = point;
        Ok(())
    }

    fn finish_path(&mut self) {
        let Some(points) = self.path.take() else {
            return;
        };
        if points.len() < 2 {
            return;
        }
        let Some(index) = self.current else {
            return;
        };
        let first = points[0];
        let closed = points
            .last()
            .is_some_and(|last| (last.x - first.x).hypot(last.y - first.y) <= 0.001);
        let op = &mut self.operations[index];
        if op.status == PreviewStatus::Emitted {
            let key = points
                .iter()
                .map(|p| ((p.x + 0.0).to_bits(), (p.y + 0.0).to_bits()))
                .collect();
            if self.seen.insert((index, key)) {
                op.paths.push(PreviewPath { points, closed });
            }
        }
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
        self.finish_path();
    }
}

fn split_comment(line: &str) -> (&str, Option<&str>) {
    match line.find(';') {
        Some(index) => (line[..index].trim(), Some(line[index + 1..].trim())),
        None => (line, None),
    }
}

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
