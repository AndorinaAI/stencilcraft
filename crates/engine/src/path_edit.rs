//! Node-level path edits on VectorCraft's anchor model (`PathData`), in millimetres.
//! Each function validates its indices and returns a printable error instead of panicking;
//! the engine wraps them in commands (`crate::Command::Path*`).

use std::collections::BTreeSet;

use kurbo::Point;
use serde::{Deserialize, Serialize};
use vectorcraft_geom::{AnchorKind, PathData, SubPath};

/// Endpoints closer than this (mm) are merged into one node instead of joined by a line.
const COINCIDENT_MM: f64 = 1e-6;

/// One node of a shape's path: its contour (subpath) and position along it, as counted by
/// `query.node-count`. A closed contour does not repeat its first node at the end.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct NodeRef {
    pub contour: usize,
    pub node: usize,
}

/// Which end of an open contour.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum PathEnd {
    Start,
    End,
}

/// Node type for `path.set-node-type`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum NodeType {
    /// No handles: a sharp corner.
    Corner,
    /// Collinear handles, a third of the way to each neighbour.
    Smooth,
}

/// Segment type for `path.set-segment`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum SegmentType {
    Line,
    Curve,
}

/// Axis for `path.average-nodes`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum NodeAxis {
    /// Same y.
    Horizontal,
    /// Same x.
    Vertical,
    /// The common centroid.
    Both,
}

/// Stroke join for `path.outline-stroke`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "kebab-case")]
pub enum StrokeJoin {
    #[default]
    Miter,
    Round,
    Bevel,
}

/// Stroke cap for `path.outline-stroke`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "kebab-case")]
pub enum StrokeCap {
    #[default]
    Butt,
    Round,
    Square,
}

/// Tolerances for `path.repair`. Setting any threshold to `0.0` disables that pass.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct PathRepairOptions {
    /// Close open contours whose ends are at most this far apart (mm, `0..=100`).
    pub close_gap_mm: f64,
    /// Fuse consecutive anchors within this distance when handles stay inside it (mm, `0..=100`).
    pub duplicate_mm: f64,
    /// Merge consecutive straight segments turning by at most this angle (degrees, `0..=45`).
    pub collinear_angle_deg: f64,
    /// Drop closed contours with exact Bezier area below this threshold (mm^2, `0..=10_000`).
    pub min_area_mm2: f64,
}

impl Default for PathRepairOptions {
    fn default() -> Self {
        Self {
            close_gap_mm: 0.25,
            duplicate_mm: 0.05,
            collinear_angle_deg: 1.0,
            min_area_mm2: 0.25,
        }
    }
}

impl PathRepairOptions {
    /// Returns true when at least one repair pass has a positive threshold.
    pub fn any_enabled(&self) -> bool {
        self.close_gap_mm > 0.0
            || self.duplicate_mm > 0.0
            || self.collinear_angle_deg > 0.0
            || self.min_area_mm2 > 0.0
    }

    /// Check that every threshold is finite, in range, and that at least one pass is active.
    pub fn validate(&self) -> Result<(), String> {
        let check = |name: &str, value: f64, max: f64| -> Result<(), String> {
            if !(value.is_finite() && (0.0..=max).contains(&value)) {
                return Err(format!("{name} must be finite and between 0 and {max}"));
            }
            Ok(())
        };
        check("close_gap_mm", self.close_gap_mm, 100.0)?;
        check("duplicate_mm", self.duplicate_mm, 100.0)?;
        check("collinear_angle_deg", self.collinear_angle_deg, 45.0)?;
        check("min_area_mm2", self.min_area_mm2, 10_000.0)?;
        if !self.any_enabled() {
            return Err("enable at least one repair pass (all tolerances are 0)".to_string());
        }
        Ok(())
    }
}

/// Summary returned by `path.repair`.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize)]
pub struct PathRepairReport {
    pub edited_ids: Vec<u64>,
    pub removed_ids: Vec<u64>,
    pub closed_contours: usize,
    pub removed_duplicates: usize,
    pub merged_collinear: usize,
    pub dropped_loops: usize,
}

impl PathRepairReport {
    /// Total number of edits performed across all passes.
    pub fn total_changes(&self) -> usize {
        self.closed_contours
            .saturating_add(self.removed_duplicates)
            .saturating_add(self.merged_collinear)
            .saturating_add(self.dropped_loops)
    }
}

/// Dry-run diagnostic returned by [`crate::Engine::preview_repair_paths`].
#[derive(Debug, Clone, PartialEq, Default)]
pub struct PathRepairPreview {
    pub report: PathRepairReport,
    pub inspected_shapes: usize,
    pub smallest_open_gap_mm: Option<f64>,
}

#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct PathRepairCounts {
    pub closed_contours: usize,
    pub removed_duplicates: usize,
    pub merged_collinear: usize,
    pub dropped_loops: usize,
}

impl PathRepairCounts {
    pub(crate) fn total(self) -> usize {
        self.closed_contours
            .saturating_add(self.removed_duplicates)
            .saturating_add(self.merged_collinear)
            .saturating_add(self.dropped_loops)
    }
}

#[derive(Debug, Clone, Default)]
pub(crate) struct PathRepairOutcome {
    pub counts: PathRepairCounts,
    pub kept_indices: Vec<usize>,
}

/// Node statistics for `query.node-count`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize)]
pub struct NodeCount {
    pub shapes: usize,
    pub contours: usize,
    pub nodes: usize,
    /// Nodes with no handles (only straight segments meet there).
    pub linear: usize,
    /// Nodes with at least one handle.
    pub bezier: usize,
}

pub(crate) fn count(path: &PathData, total: &mut NodeCount) {
    total.shapes += 1;
    total.contours += path.subpaths.len();
    for (_, _, anchor) in path.anchors() {
        total.nodes += 1;
        if anchor.has_in() || anchor.has_out() {
            total.bezier += 1;
        } else {
            total.linear += 1;
        }
    }
}

fn contour_mut(path: &mut PathData, contour: usize) -> Result<&mut SubPath, String> {
    let count = path.subpaths.len();
    path.subpaths
        .get_mut(contour)
        .ok_or_else(|| format!("no contour {contour} (path has {count})"))
}

fn check_node(path: &PathData, at: NodeRef) -> Result<(), String> {
    let sp = path.subpaths.get(at.contour).ok_or_else(|| {
        format!(
            "no contour {} (path has {})",
            at.contour,
            path.subpaths.len()
        )
    })?;
    if at.node >= sp.anchors.len() {
        return Err(format!(
            "contour {} has no node {} (it has {})",
            at.contour,
            at.node,
            sp.anchors.len()
        ));
    }
    Ok(())
}

fn check_nodes(path: &PathData, nodes: &[NodeRef]) -> Result<BTreeSet<NodeRef>, String> {
    if nodes.is_empty() {
        return Err("select at least one node".to_string());
    }
    for at in nodes {
        check_node(path, *at)?;
    }
    Ok(nodes.iter().copied().collect())
}

/// Drops contours left with fewer than two nodes; an edit that leaves nothing is an error.
pub(crate) fn finish(path: &mut PathData) -> Result<(), String> {
    path.subpaths.retain(|sp| sp.anchors.len() >= 2);
    if path.subpaths.is_empty() {
        return Err("the edit would leave no path; remove the shape instead".to_string());
    }
    Ok(())
}

/// Break at a node: a closed contour opens there; an open one splits in two.
pub(crate) fn break_at(path: &mut PathData, at: NodeRef) -> Result<(), String> {
    check_node(path, at)?;
    let sp = contour_mut(path, at.contour)?;
    let n = sp.anchors.len();
    if !sp.closed && (at.node == 0 || at.node + 1 == n) {
        return Err(format!(
            "node {} is already an end of open contour {}",
            at.node, at.contour
        ));
    }
    let pieces = sp.cut_at(&BTreeSet::from([at.node]));
    path.subpaths.splice(at.contour..=at.contour, pieces);
    Ok(())
}

/// Close an open contour; coincident ends merge into one node.
pub(crate) fn close(path: &mut PathData, contour: usize) -> Result<(), String> {
    let sp = contour_mut(path, contour)?;
    if sp.closed {
        return Err(format!("contour {contour} is already closed"));
    }
    if sp.anchors.len() < 2 {
        return Err(format!("contour {contour} needs two nodes to close"));
    }
    let closed = vectorcraft_pathops::join(&[PathData::single(sp.clone())], COINCIDENT_MM);
    path.subpaths.splice(contour..=contour, closed.subpaths);
    Ok(())
}

fn end_point(sp: &SubPath, end: PathEnd) -> Option<Point> {
    match end {
        PathEnd::Start => sp.anchors.first(),
        PathEnd::End => sp.anchors.last(),
    }
    .map(|a| a.p)
}

/// The pair of ends (one per contour) closest to each other.
fn nearest_ends(a: &SubPath, b: &SubPath) -> (PathEnd, PathEnd) {
    let mut best = (f64::INFINITY, PathEnd::End, PathEnd::Start);
    for ea in [PathEnd::End, PathEnd::Start] {
        for eb in [PathEnd::Start, PathEnd::End] {
            if let (Some(pa), Some(pb)) = (end_point(a, ea), end_point(b, eb)) {
                let d = pa.distance(pb);
                if d < best.0 {
                    best = (d, ea, eb);
                }
            }
        }
    }
    (best.1, best.2)
}

/// Join open contour `a` to open contour `b` at the given (or nearest) ends: one open contour
/// running through `a` then `b`. Coincident ends merge; otherwise a straight segment joins them.
pub(crate) fn join(
    mut a: SubPath,
    a_end: Option<PathEnd>,
    mut b: SubPath,
    b_end: Option<PathEnd>,
) -> Result<SubPath, String> {
    if a.closed || b.closed {
        return Err("only open contours can be joined".to_string());
    }
    if a.anchors.is_empty() || b.anchors.is_empty() {
        return Err("cannot join an empty contour".to_string());
    }
    let (near_a, near_b) = nearest_ends(&a, &b);
    let (a_end, b_end) = (a_end.unwrap_or(near_a), b_end.unwrap_or(near_b));
    if a_end == PathEnd::Start {
        a.reverse();
    }
    if b_end == PathEnd::End {
        b.reverse();
    }
    let (Some(last), Some(first)) = (a.anchors.last().copied(), b.anchors.first().copied()) else {
        return Err("cannot join an empty contour".to_string());
    };
    if last.p.distance(first.p) <= COINCIDENT_MM {
        b.anchors.remove(0);
        if let Some(l) = a.anchors.last_mut() {
            l.h_out = first.h_out;
            l.kind = AnchorKind::Corner;
        }
    } else {
        if let Some(l) = a.anchors.last_mut() {
            l.h_out = l.p;
        }
        if let Some(f) = b.anchors.first_mut() {
            f.h_in = f.p;
        }
    }
    a.anchors.extend(b.anchors);
    Ok(a)
}

/// Move the chosen (or nearest) ends of open contours `a` and `b` to their midpoint and fuse
/// them into one corner node.
pub(crate) fn average_and_join(
    mut a: SubPath,
    a_end: Option<PathEnd>,
    mut b: SubPath,
    b_end: Option<PathEnd>,
) -> Result<SubPath, String> {
    if a.closed || b.closed {
        return Err("only open contours can be averaged and joined".to_string());
    }
    if a.anchors.is_empty() || b.anchors.is_empty() {
        return Err("cannot join an empty contour".to_string());
    }
    let (near_a, near_b) = nearest_ends(&a, &b);
    let (a_end, b_end) = (a_end.unwrap_or(near_a), b_end.unwrap_or(near_b));
    if a_end == PathEnd::Start {
        a.reverse();
    }
    if b_end == PathEnd::End {
        b.reverse();
    }
    let (Some(last), Some(first)) = (a.anchors.last().copied(), b.anchors.first().copied()) else {
        return Err("cannot join an empty contour".to_string());
    };
    let mid = last.p.midpoint(first.p);
    let delta_a = mid - last.p;
    let delta_b = mid - first.p;
    b.anchors.remove(0);
    if let Some(l) = a.anchors.last_mut() {
        l.p = mid;
        l.h_in += delta_a;
        l.h_out = first.h_out + delta_b;
        l.kind = AnchorKind::Corner;
    }
    a.anchors.extend(b.anchors);
    Ok(a)
}

/// Move both ends of a single open contour to their midpoint and close the contour there.
pub(crate) fn average_and_close(mut sp: SubPath) -> Result<SubPath, String> {
    if sp.closed {
        return Err("contour is already closed".to_string());
    }
    if sp.anchors.len() < 3 {
        return Err("need at least three nodes to average and close one open contour".to_string());
    }
    let (Some(first), Some(last)) = (sp.anchors.first().copied(), sp.anchors.last().copied())
    else {
        return Err("cannot close an empty contour".to_string());
    };
    let mid = first.p.midpoint(last.p);
    let delta_first = mid - first.p;
    let delta_last = mid - last.p;
    sp.anchors.pop();
    if let Some(f) = sp.anchors.first_mut() {
        f.p = mid;
        f.h_out += delta_first;
        f.h_in = last.h_in + delta_last;
        f.kind = AnchorKind::Corner;
    }
    sp.closed = true;
    Ok(sp)
}

/// Drop isolated move points and empty contours from a `BezPath`, returning the cleaned path
/// and how many stray/empty contours were removed.
pub(crate) fn clean_up_bezpath(path: &kurbo::BezPath) -> (kurbo::BezPath, usize) {
    use kurbo::{BezPath, PathEl};

    let mut cleaned = BezPath::new();
    let mut current: Vec<PathEl> = Vec::new();
    let mut has_segment = false;
    let mut removed = 0usize;

    let flush = |current: &mut Vec<PathEl>,
                 has_segment: &mut bool,
                 cleaned: &mut BezPath,
                 removed: &mut usize| {
        if current.is_empty() {
            return;
        }
        if *has_segment {
            for el in current.drain(..) {
                cleaned.push(el);
            }
        } else {
            current.clear();
            *removed += 1;
        }
        *has_segment = false;
    };

    for &el in path.elements() {
        match el {
            PathEl::MoveTo(_) => {
                flush(&mut current, &mut has_segment, &mut cleaned, &mut removed);
                current.push(el);
            }
            PathEl::LineTo(_) | PathEl::QuadTo(_, _) | PathEl::CurveTo(_, _, _) => {
                has_segment = true;
                current.push(el);
            }
            PathEl::ClosePath => {
                current.push(el);
            }
        }
    }
    flush(&mut current, &mut has_segment, &mut cleaned, &mut removed);
    (cleaned, removed)
}

pub(crate) fn average(
    path: &mut PathData,
    nodes: &[NodeRef],
    axis: NodeAxis,
) -> Result<(), String> {
    let selected = check_nodes(path, nodes)?;
    let selection: Vec<(usize, usize)> = selected.iter().map(|r| (r.contour, r.node)).collect();
    let axis = match axis {
        NodeAxis::Horizontal => vectorcraft_pathops::AverageAxis::Horizontal,
        NodeAxis::Vertical => vectorcraft_pathops::AverageAxis::Vertical,
        NodeAxis::Both => vectorcraft_pathops::AverageAxis::Both,
    };
    *path = vectorcraft_pathops::average(path, &selection, axis);
    Ok(())
}

/// Move the nodes to their centroid, then fuse selected neighbours on the same contour into
/// one corner node (keeping the outer handles). Non-adjacent nodes end up coincident.
pub(crate) fn merge(path: &mut PathData, nodes: &[NodeRef]) -> Result<(), String> {
    if nodes.len() < 2 {
        return Err("select at least two nodes to merge".to_string());
    }
    average(path, nodes, NodeAxis::Both)?;
    let selected: BTreeSet<NodeRef> = nodes.iter().copied().collect();
    for (ci, sp) in path.subpaths.iter_mut().enumerate() {
        let is_selected = |i: usize| {
            selected.contains(&NodeRef {
                contour: ci,
                node: i,
            })
        };
        let mut kept: Vec<(vectorcraft_geom::Anchor, bool)> = Vec::with_capacity(sp.anchors.len());
        for (i, anchor) in sp.anchors.iter().enumerate() {
            let sel = is_selected(i);
            if let Some((last, last_sel)) = kept.last_mut()
                && sel
                && *last_sel
                && last.p.distance(anchor.p) <= COINCIDENT_MM
            {
                last.h_out = anchor.h_out;
                last.kind = AnchorKind::Corner;
                continue;
            }
            kept.push((*anchor, sel));
        }
        // A closed contour also fuses across its seam.
        if sp.closed && kept.len() > 1 {
            let first = kept.first().copied();
            let last = kept.last().copied();
            if let (Some((f, true)), Some((l, true))) = (first, last)
                && f.p.distance(l.p) <= COINCIDENT_MM
            {
                kept.pop();
                if let Some((f, _)) = kept.first_mut() {
                    f.h_in = l.h_in;
                    f.kind = AnchorKind::Corner;
                }
            }
        }
        sp.anchors = kept.into_iter().map(|(a, _)| a).collect();
    }
    finish(path)
}

pub(crate) fn delete_nodes(path: &mut PathData, nodes: &[NodeRef]) -> Result<(), String> {
    let selected = check_nodes(path, nodes)?;
    // Highest index first so earlier indices stay valid.
    for at in selected.iter().rev() {
        let sp = contour_mut(path, at.contour)?;
        if sp.anchors.len() <= 2 {
            sp.anchors.clear();
        } else {
            vectorcraft_pathops::remove_anchor(sp, at.node);
        }
    }
    finish(path)
}

pub(crate) fn set_node_type(
    path: &mut PathData,
    nodes: &[NodeRef],
    kind: NodeType,
) -> Result<(), String> {
    let selected = check_nodes(path, nodes)?;
    for at in selected {
        let sp = contour_mut(path, at.contour)?;
        match kind {
            NodeType::Corner => {
                if let Some(anchor) = sp.anchors.get_mut(at.node) {
                    anchor.retract();
                }
            }
            NodeType::Smooth => {
                if !sp.smooth_anchor(at.node) {
                    return Err(format!(
                        "node {} of contour {} has coincident neighbours and no direction to smooth along",
                        at.node, at.contour
                    ));
                }
            }
        }
    }
    Ok(())
}

pub(crate) fn set_segment(
    path: &mut PathData,
    contour: usize,
    segment: usize,
    kind: SegmentType,
) -> Result<(), String> {
    let sp = contour_mut(path, contour)?;
    let n = sp.anchors.len();
    if segment >= sp.segment_count() {
        return Err(format!(
            "contour {contour} has no segment {segment} (it has {})",
            sp.segment_count()
        ));
    }
    let (i0, i1) = (segment, (segment + 1) % n);
    let (Some(a), Some(b)) = (
        sp.anchors.get(i0).map(|a| a.p),
        sp.anchors.get(i1).map(|a| a.p),
    ) else {
        return Err(format!("contour {contour} has no segment {segment}"));
    };
    let (out, inn) = match kind {
        SegmentType::Line => (a, b),
        SegmentType::Curve if !sp.segment_is_line(segment) => return Ok(()),
        SegmentType::Curve => (a.lerp(b, 1.0 / 3.0), a.lerp(b, 2.0 / 3.0)),
    };
    if let Some(anchor) = sp.anchors.get_mut(i0) {
        anchor.h_out = out;
        if kind == SegmentType::Line {
            anchor.kind = AnchorKind::Corner;
        }
    }
    if let Some(anchor) = sp.anchors.get_mut(i1) {
        anchor.h_in = inn;
        if kind == SegmentType::Line {
            anchor.kind = AnchorKind::Corner;
        }
    }
    Ok(())
}

/// Reverse the direction (winding / traversal order) of every contour in `path`.
pub(crate) fn reverse(path: &mut PathData) -> Result<(), String> {
    if path.subpaths.is_empty() {
        return Err("the shape has no contours to reverse".to_string());
    }
    for sp in &mut path.subpaths {
        sp.reverse();
    }
    Ok(())
}

/// Cap input nodes before subdividing so repeated Add Anchor Points cannot exhaust memory.
const MAX_ADD_ANCHOR_NODES: usize = 50_000;

/// Insert a midpoint anchor on every segment of every contour in `path`.
pub(crate) fn add_anchor_points(path: &mut PathData) -> Result<(), String> {
    if path.subpaths.is_empty() {
        return Err("the shape has no contours to subdivide".to_string());
    }
    let nodes: usize = path.subpaths.iter().map(|sp| sp.anchors.len()).sum();
    if nodes > MAX_ADD_ANCHOR_NODES {
        return Err(format!(
            "the shape already has {nodes} nodes (limit {MAX_ADD_ANCHOR_NODES} before subdividing)"
        ));
    }
    *path = vectorcraft_pathops::add_anchor_points(path);
    Ok(())
}

pub(crate) fn outline_stroke(
    path: &PathData,
    width_mm: f64,
    join: StrokeJoin,
    cap: StrokeCap,
    miter_limit: f64,
) -> PathData {
    let join = match join {
        StrokeJoin::Miter => vectorcraft_pathops::Join::Miter,
        StrokeJoin::Round => vectorcraft_pathops::Join::Round,
        StrokeJoin::Bevel => vectorcraft_pathops::Join::Bevel,
    };
    let cap = match cap {
        StrokeCap::Butt => vectorcraft_pathops::Cap::Butt,
        StrokeCap::Round => vectorcraft_pathops::Cap::Round,
        StrokeCap::Square => vectorcraft_pathops::Cap::Square,
    };
    vectorcraft_pathops::outline_stroke(path, width_mm, cap, join, miter_limit)
}

fn point_is_finite(p: Point) -> bool {
    p.x.is_finite() && p.y.is_finite()
}

fn anchor_is_finite(a: &vectorcraft_geom::Anchor) -> bool {
    point_is_finite(a.p) && point_is_finite(a.h_in) && point_is_finite(a.h_out)
}

fn recompute_kind(a: &mut vectorcraft_geom::Anchor) {
    if a.has_in() && a.has_out() {
        let va = a.h_in - a.p;
        let vb = a.h_out - a.p;
        let cross = va.cross(vb);
        if cross.abs() <= 1e-6 * va.hypot().max(1.0) * vb.hypot().max(1.0) && va.dot(vb) < 0.0 {
            a.kind = AnchorKind::Smooth;
            return;
        }
    }
    a.kind = AnchorKind::Corner;
}

fn unit_dir(from: Point, to: Point) -> Option<(f64, f64)> {
    let dx = to.x - from.x;
    let dy = to.y - from.y;
    let len = dx.hypot(dy);
    if !len.is_finite() || len <= COINCIDENT_MM {
        return None;
    }
    Some((dx / len, dy / len))
}

fn dot(a: (f64, f64), b: (f64, f64)) -> f64 {
    a.0 * b.0 + a.1 * b.1
}

/// Expand a closed single-anchor subpath with active curve handles back into two cubics.
/// `PathData::from_bezpath` merges the closing endpoint of a closed single-cubic loop into
/// `anchors[0]`, where `SubPath::segment_count` returns `0` and `to_bezpath` drops the curve.
fn expand_single_anchor_closed_curve(sp: &mut SubPath) -> Result<(), String> {
    if !sp.closed || sp.anchors.len() != 1 {
        return Ok(());
    }
    let Some(a) = sp.anchors.first().copied() else {
        return Ok(());
    };
    if !a.has_in() && !a.has_out() {
        return Ok(());
    }
    let cubic = kurbo::CubicBez::new(a.p, a.h_out, a.h_in, a.p);
    let left = kurbo::ParamCurve::subsegment(&cubic, 0.0..0.5);
    let right = kurbo::ParamCurve::subsegment(&cubic, 0.5..1.0);
    let a0 = vectorcraft_geom::Anchor::with_handles(left.p0, right.p2, left.p1);
    let a1 = vectorcraft_geom::Anchor::with_handles(left.p3, left.p2, right.p1);
    if !anchor_is_finite(&a0) || !anchor_is_finite(&a1) {
        return Err("path contains non-finite coordinates".to_string());
    }
    sp.anchors = vec![a0, a1];
    Ok(())
}

/// Prevent collapsing a closed 3-anchor contour into a 2-anchor contour when doing so would
/// eliminate all curve handles or drop its enclosed area below `min_area_mm2`.
fn can_merge_closed_to_two(
    before: &[vectorcraft_geom::Anchor; 3],
    after: &[vectorcraft_geom::Anchor; 2],
    min_area_mm2: f64,
) -> bool {
    let has_surviving_curve =
        after[0].has_in() || after[0].has_out() || after[1].has_in() || after[1].has_out();
    if !has_surviving_curve {
        return false;
    }
    if min_area_mm2 > 0.0 {
        let before_sp = SubPath::new(before.to_vec(), true);
        let after_sp = SubPath::new(after.to_vec(), true);
        if closed_contour_meets_min_area(&before_sp, min_area_mm2)
            && !closed_contour_meets_min_area(&after_sp, min_area_mm2)
        {
            return false;
        }
    }
    true
}

/// Returns true when replacing a valid closed contour (`>= min_area_mm2`) with `after`
/// would drop its filled area below `min_area_mm2`.
fn drops_valid_closed_contour(before: &SubPath, after: &SubPath, min_area_mm2: f64) -> bool {
    min_area_mm2 > 0.0
        && before.closed
        && after.closed
        && closed_contour_meets_min_area(before, min_area_mm2)
        && !closed_contour_meets_min_area(after, min_area_mm2)
}

/// Remove seam duplicates where the closing anchor coincides with the start anchor.
fn remove_seam_duplicates_subpath(sp: &mut SubPath, eps: f64, min_area_mm2: f64) -> usize {
    if !sp.closed || eps <= 0.0 {
        return 0;
    }
    let before = (min_area_mm2 > 0.0 && sp.closed).then(|| sp.clone());
    let mut removed = 0usize;
    while sp.anchors.len() > 2 {
        let Some(first) = sp.anchors.first().copied() else {
            break;
        };
        let Some(last) = sp.anchors.last().copied() else {
            break;
        };
        if last.p.distance(first.p) > eps
            || last.h_out.distance(last.p) > eps
            || first.h_in.distance(first.p) > eps
        {
            break;
        }
        let mut merged_first = first;
        merged_first.h_in = if last.has_in() {
            last.h_in
        } else {
            merged_first.p
        };
        recompute_kind(&mut merged_first);
        if sp.anchors.len() == 3 {
            let Some(mid) = sp.anchors.get(1).copied() else {
                break;
            };
            if !can_merge_closed_to_two(&[first, mid, last], &[merged_first, mid], min_area_mm2) {
                break;
            }
        }
        sp.anchors.pop();
        if let Some(f) = sp.anchors.first_mut() {
            *f = merged_first;
        }
        removed = removed.saturating_add(1);
    }
    if removed > 0
        && let Some(before) = before
        && drops_valid_closed_contour(&before, sp, min_area_mm2)
    {
        *sp = before;
        return 0;
    }
    removed
}

/// Returns true for open straight contours with two or more collinear anchors and no curves.
fn is_open_straight_line(sp: &SubPath) -> bool {
    if sp.closed || sp.anchors.len() < 2 {
        return false;
    }
    if (0..sp.segment_count()).any(|i| !sp.segment_is_line(i)) {
        return false;
    }
    if sp.anchors.len() == 2 {
        return true;
    }
    let Some(first) = sp.anchors.first().map(|a| a.p) else {
        return false;
    };
    let Some(far) = sp
        .anchors
        .iter()
        .map(|a| a.p)
        .max_by(|a, b| a.distance(first).total_cmp(&b.distance(first)))
    else {
        return false;
    };
    let dir = far - first;
    let len = dir.hypot();
    if !len.is_finite() {
        return false;
    }
    if len <= COINCIDENT_MM {
        return true;
    }
    let ux = dir.x / len;
    let uy = dir.y / len;
    sp.anchors.iter().all(|a| {
        let d = a.p - first;
        (d.x * uy - d.y * ux).abs() <= COINCIDENT_MM
    })
}

/// Returns the closed contour used to guard `min_area_mm2`: either `sp` itself when already
/// closed, or the unfused closing result when `sp` is an eligible open contour within
/// `close_gap_mm`.
fn closed_for_area_guard(sp: &SubPath, close_gap_mm: f64) -> Option<SubPath> {
    if sp.closed {
        return Some(sp.clone());
    }
    if close_gap_mm <= 0.0 || is_open_straight_line(sp) {
        return None;
    }
    let (Some(first), Some(last)) = (sp.anchors.first(), sp.anchors.last()) else {
        return None;
    };
    let gap = last.p.distance(first.p);
    if !gap.is_finite() || gap > close_gap_mm {
        return None;
    }
    let mut closed = sp.clone();
    if let Some(l) = closed.anchors.last_mut() {
        l.h_out = l.p;
        recompute_kind(l);
    }
    if let Some(f) = closed.anchors.first_mut() {
        f.h_in = f.p;
        recompute_kind(f);
    }
    closed.closed = true;
    Some(closed)
}

fn triangle_area(a: Point, b: Point, c: Point) -> f64 {
    0.5 * ((b.x - a.x) * (c.y - b.y) - (b.y - a.y) * (c.x - b.x)).abs()
}

fn closed_guard_area(sp: &SubPath, close_gap_mm: f64) -> Option<f64> {
    closed_for_area_guard(sp, close_gap_mm).and_then(|closed| closed_contour_filled_area(&closed))
}

fn preserves_area_guard(candidate: &SubPath, close_gap_mm: f64, min_area_mm2: f64) -> bool {
    closed_for_area_guard(candidate, close_gap_mm)
        .is_some_and(|closed| closed_contour_meets_min_area(&closed, min_area_mm2))
}

/// Per-removal fixed-point duplicate cleanup used only when the fast batch pass would drop a
/// valid (or soon-to-close valid) contour below `min_area_mm2`. Uses an O(1) triangle-area lower
/// bound for straight interior removals so dense thin contours avoid O(n^2) clones and area calls.
fn remove_duplicates_guarded_fixed_point(
    sp: &mut SubPath,
    eps: f64,
    close_gap_mm: f64,
    min_area_mm2: f64,
) -> usize {
    let mut lower_bound_area = closed_guard_area(sp, close_gap_mm).unwrap_or(0.0);
    if !lower_bound_area.is_finite() {
        return 0;
    }
    let mut removed = 0usize;
    loop {
        let mut step = 0usize;
        let anchors = std::mem::take(&mut sp.anchors);
        let total = anchors.len();
        let mut kept: Vec<vectorcraft_geom::Anchor> = Vec::with_capacity(total);
        for (i, &curr) in anchors.iter().enumerate() {
            let remaining_after = total.saturating_sub(i + 1);
            let resulting_len = kept.len().saturating_add(remaining_after);
            if resulting_len >= 2
                && let Some(&prev) = kept.last()
                && prev.p.distance(curr.p) <= eps
                && prev.h_out.distance(prev.p) <= eps
                && curr.h_in.distance(curr.p) <= eps
            {
                let mut merged_prev = prev;
                if !sp.closed && i + 1 == total {
                    merged_prev.h_out = merged_prev.p;
                    merged_prev.kind = AnchorKind::Corner;
                } else {
                    merged_prev.h_out = if curr.has_out() {
                        curr.h_out
                    } else {
                        merged_prev.p
                    };
                    recompute_kind(&mut merged_prev);
                }
                let allowed_two = if sp.closed && resulting_len == 2 {
                    if kept.len() == 2 {
                        kept.first().copied().is_some_and(|first_kept| {
                            can_merge_closed_to_two(
                                &[first_kept, prev, curr],
                                &[first_kept, merged_prev],
                                min_area_mm2,
                            )
                        })
                    } else {
                        anchors.get(i + 1).copied().is_some_and(|next| {
                            can_merge_closed_to_two(
                                &[prev, curr, next],
                                &[merged_prev, next],
                                min_area_mm2,
                            )
                        })
                    }
                } else {
                    true
                };
                if allowed_two {
                    let next_anchor = anchors
                        .get(i + 1)
                        .copied()
                        .or_else(|| sp.closed.then(|| kept.first().copied()).flatten());
                    let straight_safe = (sp.closed || i + 1 < total)
                        && !prev.has_out()
                        && !curr.has_in()
                        && !curr.has_out()
                        && next_anchor.is_some_and(|n| !n.has_in());
                    if straight_safe
                        && let Some(next) = next_anchor
                        && (sp.closed || resulting_len >= 3)
                    {
                        let tri = triangle_area(prev.p, curr.p, next.p);
                        if tri.is_finite() && lower_bound_area - tri >= min_area_mm2 {
                            if let Some(last_mut) = kept.last_mut() {
                                *last_mut = merged_prev;
                            }
                            lower_bound_area -= tri;
                            removed = removed.saturating_add(1);
                            step = step.saturating_add(1);
                            continue;
                        }
                    }
                    let mut cand_anchors = Vec::with_capacity(resulting_len);
                    cand_anchors.extend_from_slice(&kept);
                    if let Some(last_mut) = cand_anchors.last_mut() {
                        *last_mut = merged_prev;
                    }
                    if let Some(tail) = anchors.get(i + 1..) {
                        cand_anchors.extend_from_slice(tail);
                    }
                    let candidate = SubPath::new(cand_anchors, sp.closed);
                    if let Some(exact) = closed_guard_area(&candidate, close_gap_mm)
                        && exact.is_finite()
                        && exact >= min_area_mm2
                    {
                        if let Some(last_mut) = kept.last_mut() {
                            *last_mut = merged_prev;
                        }
                        lower_bound_area = exact;
                        removed = removed.saturating_add(1);
                        step = step.saturating_add(1);
                        continue;
                    }
                }
            }
            kept.push(curr);
        }
        sp.anchors = kept;
        if sp.closed {
            while sp.anchors.len() > 2 {
                let len = sp.anchors.len();
                let (Some(first), Some(last)) =
                    (sp.anchors.first().copied(), sp.anchors.last().copied())
                else {
                    break;
                };
                if last.p.distance(first.p) > eps
                    || last.h_out.distance(last.p) > eps
                    || first.h_in.distance(first.p) > eps
                {
                    break;
                }
                let mut merged_first = first;
                merged_first.h_in = if last.has_in() {
                    last.h_in
                } else {
                    merged_first.p
                };
                recompute_kind(&mut merged_first);
                if len == 3 {
                    let Some(mid) = sp.anchors.get(1).copied() else {
                        break;
                    };
                    if !can_merge_closed_to_two(
                        &[first, mid, last],
                        &[merged_first, mid],
                        min_area_mm2,
                    ) {
                        break;
                    }
                }
                let prev = sp.anchors.get(len - 2).copied();
                let straight_safe = prev.is_some_and(|p| !p.has_out())
                    && !last.has_in()
                    && !last.has_out()
                    && !first.has_in();
                if straight_safe && let Some(p) = prev {
                    let tri = triangle_area(p.p, last.p, first.p);
                    if tri.is_finite() && lower_bound_area - tri >= min_area_mm2 {
                        sp.anchors.pop();
                        if let Some(first_mut) = sp.anchors.first_mut() {
                            *first_mut = merged_first;
                        }
                        lower_bound_area -= tri;
                        removed = removed.saturating_add(1);
                        step = step.saturating_add(1);
                        continue;
                    }
                }
                let mut candidate = sp.clone();
                candidate.anchors.pop();
                if let Some(first_mut) = candidate.anchors.first_mut() {
                    *first_mut = merged_first;
                }
                if let Some(exact) = closed_guard_area(&candidate, close_gap_mm)
                    && exact.is_finite()
                    && exact >= min_area_mm2
                {
                    *sp = candidate;
                    lower_bound_area = exact;
                    removed = removed.saturating_add(1);
                    step = step.saturating_add(1);
                } else {
                    break;
                }
            }
        }
        if step == 0 {
            break;
        }
    }
    removed
}

/// Remove consecutive duplicate anchors (and seam duplicates on closed contours) while
/// preserving curved segments and avoiding phantom handles or chained drift.
fn remove_duplicates_subpath(
    sp: &mut SubPath,
    eps: f64,
    close_gap_mm: f64,
    min_area_mm2: f64,
) -> usize {
    if eps <= 0.0 || sp.anchors.len() < 2 {
        return 0;
    }
    let guard_area = min_area_mm2 > 0.0 && preserves_area_guard(sp, close_gap_mm, min_area_mm2);
    let before = guard_area.then(|| sp.clone());
    let mut removed = 0usize;
    let anchors = std::mem::take(&mut sp.anchors);
    let mut kept: Vec<vectorcraft_geom::Anchor> = Vec::with_capacity(anchors.len());
    let total = anchors.len();
    for (i, &curr) in anchors.iter().enumerate() {
        let remaining_after = total.saturating_sub(i + 1);
        let resulting_len = kept.len().saturating_add(remaining_after);
        if resulting_len >= 2
            && let Some(&prev) = kept.last()
            && prev.p.distance(curr.p) <= eps
            && prev.h_out.distance(prev.p) <= eps
            && curr.h_in.distance(curr.p) <= eps
        {
            let mut merged_prev = prev;
            if !sp.closed && i + 1 == total {
                merged_prev.h_out = merged_prev.p;
                merged_prev.kind = AnchorKind::Corner;
            } else {
                merged_prev.h_out = if curr.has_out() {
                    curr.h_out
                } else {
                    merged_prev.p
                };
                recompute_kind(&mut merged_prev);
            }
            let allowed = if sp.closed && resulting_len == 2 {
                if kept.len() == 2 {
                    if let Some(&first_kept) = kept.first() {
                        can_merge_closed_to_two(
                            &[first_kept, prev, curr],
                            &[first_kept, merged_prev],
                            min_area_mm2,
                        )
                    } else {
                        false
                    }
                } else if let Some(&next) = anchors.get(i + 1) {
                    can_merge_closed_to_two(&[prev, curr, next], &[merged_prev, next], min_area_mm2)
                } else {
                    false
                }
            } else {
                true
            };
            if allowed {
                if let Some(last_mut) = kept.last_mut() {
                    *last_mut = merged_prev;
                }
                removed = removed.saturating_add(1);
                continue;
            }
        }
        kept.push(curr);
    }
    sp.anchors = kept;
    removed = removed.saturating_add(remove_seam_duplicates_subpath(sp, eps, min_area_mm2));
    if removed > 0
        && let Some(before) = before
        && !preserves_area_guard(sp, close_gap_mm, min_area_mm2)
    {
        *sp = before;
        return remove_duplicates_guarded_fixed_point(sp, eps, close_gap_mm, min_area_mm2);
    }
    removed
}

/// Close an open contour when its endpoints lie within `close_gap_mm`, leaving open
/// straight lines (two or more collinear anchors) open.
fn close_open_subpath(
    sp: &mut SubPath,
    close_gap_mm: f64,
    duplicate_mm: f64,
    min_area_mm2: f64,
) -> bool {
    if close_gap_mm <= 0.0 || sp.closed || sp.anchors.len() < 2 {
        return false;
    }
    if is_open_straight_line(sp) {
        return false;
    }
    let (Some(first), Some(last)) = (sp.anchors.first().copied(), sp.anchors.last().copied())
    else {
        return false;
    };
    let gap = last.p.distance(first.p);
    if !gap.is_finite() || gap > close_gap_mm {
        return false;
    }
    let mut unfused = sp.clone();
    if let Some(l) = unfused.anchors.last_mut() {
        l.h_out = l.p;
        recompute_kind(l);
    }
    if let Some(f) = unfused.anchors.first_mut() {
        f.h_in = f.p;
        recompute_kind(f);
    }
    unfused.closed = true;

    let fuse_eps = COINCIDENT_MM.max(duplicate_mm);
    if sp.anchors.len() >= 3 && gap <= fuse_eps {
        let mut fused = sp.clone();
        fused.anchors.pop();
        if let Some(f) = fused.anchors.first_mut() {
            f.h_in = if last.has_in() { last.h_in } else { f.p };
            recompute_kind(f);
        }
        fused.closed = true;
        let allow_three_to_two = if sp.anchors.len() == 3 {
            let mut first_closed = first;
            first_closed.h_in = first.p;
            let mut last_closed = last;
            last_closed.h_out = last.p;
            let merged_first = fused.anchors[0];
            sp.anchors.get(1).copied().is_some_and(|mid| {
                can_merge_closed_to_two(
                    &[first_closed, mid, last_closed],
                    &[merged_first, mid],
                    min_area_mm2,
                )
            })
        } else {
            true
        };
        if allow_three_to_two && !drops_valid_closed_contour(&unfused, &fused, min_area_mm2) {
            *sp = fused;
        } else {
            *sp = unfused;
        }
    } else {
        *sp = unfused;
    }
    true
}

fn is_straight_interior(
    prev: vectorcraft_geom::Anchor,
    mid: vectorcraft_geom::Anchor,
    next: vectorcraft_geom::Anchor,
) -> bool {
    !prev.has_out() && !mid.has_in() && !mid.has_out() && !next.has_in()
}

/// Merge consecutive collinear straight segments (including across a closed seam) while
/// preserving curves and checking cumulative run direction so gentle polygons do not collapse.
/// Runs maximal-run passes to a fixed point so the result is strictly idempotent.
fn merge_collinear_subpath(sp: &mut SubPath, angle_deg: f64, min_area_mm2: f64) -> usize {
    if angle_deg <= 0.0 {
        return 0;
    }
    let before = (min_area_mm2 > 0.0 && sp.closed).then(|| sp.clone());
    let cos_tol = angle_deg.to_radians().cos();
    let mut total = 0usize;
    loop {
        let step = merge_collinear_once(sp, cos_tol);
        if step == 0 {
            break;
        }
        total = total.saturating_add(step);
    }
    if total > 0
        && let Some(before) = before
        && drops_valid_closed_contour(&before, sp, min_area_mm2)
    {
        *sp = before;
        return 0;
    }
    total
}

fn merge_collinear_once(sp: &mut SubPath, cos_tol: f64) -> usize {
    let n = sp.anchors.len();
    let has_curve = (0..sp.segment_count()).any(|i| !sp.segment_is_line(i));
    let min_anchors = if sp.closed {
        if has_curve { 2 } else { 3 }
    } else {
        2
    };
    if n <= min_anchors {
        return 0;
    }
    let start = if sp.closed {
        (0..n)
            .find(|&i| {
                let prev = sp.anchors[(i + n - 1) % n];
                let curr = sp.anchors[i];
                let next = sp.anchors[(i + 1) % n];
                !is_straight_interior(prev, curr, next)
                    || match (unit_dir(prev.p, curr.p), unit_dir(curr.p, next.p)) {
                        (Some(d1), Some(d2)) => dot(d1, d2) < cos_tol,
                        _ => true,
                    }
            })
            .unwrap_or(0)
    } else {
        0
    };
    let anchor_at = |k: usize| sp.anchors[(start + k) % n];
    let end = if sp.closed { n + 1 } else { n };
    let first = anchor_at(0);
    let mut kept = Vec::with_capacity(n);
    kept.push(first);
    let mut run_start = first;
    let mut pending: Option<vectorcraft_geom::Anchor> = None;
    let mut run_first_dir: Option<(f64, f64)> = None;
    let mut prev_edge_dir: Option<(f64, f64)> = None;
    let mut merged = 0usize;
    for i in 1..end {
        let next = anchor_at(i);
        let is_closing = sp.closed && i == n;
        if let Some(mid) = pending {
            let projected = kept.len().saturating_add(n.saturating_sub(i));
            let can_merge = projected >= min_anchors
                && is_straight_interior(run_start, mid, next)
                && match (
                    run_first_dir,
                    prev_edge_dir,
                    unit_dir(mid.p, next.p),
                    unit_dir(run_start.p, next.p),
                ) {
                    (Some(d_first), Some(d_prev), Some(d_next), Some(d_chord)) => {
                        dot(d_prev, d_next) >= cos_tol
                            && dot(d_first, d_next) >= cos_tol
                            && dot(d_first, d_chord) >= cos_tol
                    }
                    _ => false,
                };
            if can_merge {
                merged = merged.saturating_add(1);
                if is_closing {
                    pending = None;
                } else {
                    pending = Some(next);
                    prev_edge_dir = unit_dir(mid.p, next.p);
                }
            } else {
                kept.push(mid);
                run_start = mid;
                if is_closing {
                    pending = None;
                } else {
                    pending = Some(next);
                    run_first_dir = unit_dir(mid.p, next.p);
                    prev_edge_dir = run_first_dir;
                }
            }
        } else if !is_closing {
            pending = Some(next);
            run_first_dir = unit_dir(run_start.p, next.p);
            prev_edge_dir = run_first_dir;
        }
    }
    if let Some(last_node) = pending {
        kept.push(last_node);
    }
    if sp.closed && start == 0 && kept.len() > min_anchors {
        let (before, mid, next) = (kept[kept.len() - 1], kept[0], kept[1]);
        if is_straight_interior(before, mid, next)
            && let (Some(d1), Some(d2), Some(d_chord)) = (
                unit_dir(before.p, mid.p),
                unit_dir(mid.p, next.p),
                unit_dir(before.p, next.p),
            )
            && dot(d1, d2) >= cos_tol
            && dot(d1, d_chord) >= cos_tol
            && dot(d2, d_chord) >= cos_tol
        {
            kept.remove(0);
            merged = merged.saturating_add(1);
        }
    }
    if merged > 0 {
        sp.anchors = kept;
    }
    merged
}

/// Smallest endpoint gap among open contours eligible for closing (excluding isolated
/// two-node straight lines and closed contours).
pub(crate) fn smallest_open_gap_mm(path: &PathData) -> Option<f64> {
    let mut smallest: Option<f64> = None;
    for sp in &path.subpaths {
        if sp.closed || sp.anchors.len() < 2 || is_open_straight_line(sp) {
            continue;
        }
        let (Some(first), Some(last)) = (sp.anchors.first(), sp.anchors.last()) else {
            continue;
        };
        let gap = last.p.distance(first.p);
        if gap.is_finite() {
            smallest = Some(smallest.map_or(gap, |cur| cur.min(gap)));
        }
    }
    smallest
}

/// Returns the nonzero-fill area of a closed contour in mm^2 (`Some(f64::INFINITY)` when
/// `TooComplex` so the contour is conservatively kept).
fn closed_contour_filled_area(sp: &SubPath) -> Option<f64> {
    const NORM_SPAN: f64 = 1e7;
    const NORM_AREA: f64 = NORM_SPAN * NORM_SPAN;

    let single = PathData::single(sp.clone());
    let bounds = single.bounds()?;
    let width = bounds.width();
    let height = bounds.height();
    if !width.is_finite() || !height.is_finite() || width <= 0.0 || height <= 0.0 {
        return Some(0.0);
    }
    let bbox_area = width * height;
    if bbox_area.is_nan() {
        return None;
    }
    let shifted = single.transformed(kurbo::Affine::translate((-bounds.x0, -bounds.y0)));
    let scale_x = NORM_SPAN / width;
    let scale_y = NORM_SPAN / height;
    let mut best: Option<f64> = None;
    if scale_x.is_finite() && scale_y.is_finite() {
        let normalized = shifted.transformed(kurbo::Affine::scale_non_uniform(scale_x, scale_y));
        match vectorcraft_pathops::try_area(&normalized, vectorcraft_geom::FillRule::NonZero) {
            Ok(norm_area) if norm_area.is_finite() => {
                best = Some((norm_area / NORM_AREA) * bbox_area);
            }
            Err(vectorcraft_pathops::PathOpsError::TooComplex) => return Some(f64::INFINITY),
            Ok(_) | Err(_) => {}
        }
    }
    match vectorcraft_pathops::try_area(&shifted, vectorcraft_geom::FillRule::NonZero) {
        Ok(area) if area.is_finite() => Some(best.map_or(area, |b| b.max(area))),
        Err(vectorcraft_pathops::PathOpsError::TooComplex) => Some(f64::INFINITY),
        Ok(_) | Err(_) => {
            if let Some(b) = best {
                Some(b)
            } else {
                let net_area = sp.signed_area().abs();
                net_area.is_finite().then_some(net_area)
            }
        }
    }
}

/// Returns true if a closed contour encloses at least `min_area_mm2` (mm^2).
/// Rejects contours whose bounding box is below `min_area_mm2` (including multiply-wound
/// specks whose signed area sums across laps), then measures the nonzero-fill area via
/// `vectorcraft_pathops::try_area` on a copy normalized to `1e7 x 1e7` (maximizing sweep
/// resolution relative to the `1e-6` floor) and falls back to the origin-shifted geometry
/// if the normalized measurement falls below `min_area_mm2` or fails.
fn closed_contour_meets_min_area(sp: &SubPath, min_area_mm2: f64) -> bool {
    let single = PathData::single(sp.clone());
    let Some(bounds) = single.bounds() else {
        return false;
    };
    let width = bounds.width();
    let height = bounds.height();
    if !width.is_finite() || !height.is_finite() || width <= 0.0 || height <= 0.0 {
        return false;
    }
    let bbox_area = width * height;
    if bbox_area.is_nan() || bbox_area < min_area_mm2 {
        return false;
    }
    closed_contour_filled_area(sp).is_some_and(|area| area >= min_area_mm2)
}

/// Apply the enabled `path.repair` passes in idempotent order without flattening curves:
/// remove duplicates, close small gaps, merge collinear straight runs, and drop tiny closed
/// loops (plus degenerate contours with fewer than two anchors when `min_area_mm2 > 0`).
pub(crate) fn repair_path(
    path: &mut PathData,
    options: PathRepairOptions,
) -> Result<PathRepairOutcome, String> {
    options.validate()?;
    if path
        .subpaths
        .iter()
        .flat_map(|sp| sp.anchors.iter())
        .any(|a| !anchor_is_finite(a))
    {
        return Err("path contains non-finite coordinates".to_string());
    }
    let mut counts = PathRepairCounts::default();
    let mut retained = Vec::with_capacity(path.subpaths.len());
    let mut kept_indices = Vec::with_capacity(path.subpaths.len());
    for (old_idx, mut sp) in path.subpaths.drain(..).enumerate() {
        expand_single_anchor_closed_curve(&mut sp)?;
        counts.removed_duplicates =
            counts
                .removed_duplicates
                .saturating_add(remove_duplicates_subpath(
                    &mut sp,
                    options.duplicate_mm,
                    options.close_gap_mm,
                    options.min_area_mm2,
                ));
        if close_open_subpath(
            &mut sp,
            options.close_gap_mm,
            options.duplicate_mm,
            options.min_area_mm2,
        ) {
            counts.closed_contours = counts.closed_contours.saturating_add(1);
            counts.removed_duplicates =
                counts
                    .removed_duplicates
                    .saturating_add(remove_duplicates_subpath(
                        &mut sp,
                        options.duplicate_mm,
                        options.close_gap_mm,
                        options.min_area_mm2,
                    ));
        }
        loop {
            let merged =
                merge_collinear_subpath(&mut sp, options.collinear_angle_deg, options.min_area_mm2);
            counts.merged_collinear = counts.merged_collinear.saturating_add(merged);
            if merged == 0 {
                break;
            }
            let extra_dups = remove_duplicates_subpath(
                &mut sp,
                options.duplicate_mm,
                options.close_gap_mm,
                options.min_area_mm2,
            );
            counts.removed_duplicates = counts.removed_duplicates.saturating_add(extra_dups);
            if extra_dups == 0 {
                break;
            }
        }
        if sp.anchors.len() < 2 {
            if options.min_area_mm2 > 0.0 {
                counts.dropped_loops = counts.dropped_loops.saturating_add(1);
                continue;
            }
            retained.push(sp);
            kept_indices.push(old_idx);
            continue;
        }
        if options.min_area_mm2 > 0.0
            && sp.closed
            && !closed_contour_meets_min_area(&sp, options.min_area_mm2)
        {
            counts.dropped_loops = counts.dropped_loops.saturating_add(1);
            continue;
        }
        retained.push(sp);
        kept_indices.push(old_idx);
    }
    path.subpaths = retained;
    Ok(PathRepairOutcome {
        counts,
        kept_indices,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use vectorcraft_geom::Anchor;

    fn opts(close: f64, dup: f64, angle: f64, min_area: f64) -> PathRepairOptions {
        PathRepairOptions {
            close_gap_mm: close,
            duplicate_mm: dup,
            collinear_angle_deg: angle,
            min_area_mm2: min_area,
        }
    }

    #[test]
    fn repair_closes_small_gap_and_keeps_isolated_line_open() {
        let mut line = PathData::single(SubPath::new(
            vec![
                Anchor::corner(Point::new(0.0, 0.0)),
                Anchor::corner(Point::new(0.1, 0.0)),
            ],
            false,
        ));
        let counts = repair_path(&mut line, opts(0.25, 0.0, 0.0, 0.0))
            .unwrap()
            .counts;
        assert_eq!(counts.closed_contours, 0);
        assert!(!line.subpaths[0].closed);

        let mut open_sq = PathData::single(SubPath::new(
            vec![
                Anchor::corner(Point::new(0.0, 0.0)),
                Anchor::corner(Point::new(10.0, 0.0)),
                Anchor::corner(Point::new(10.0, 10.0)),
                Anchor::corner(Point::new(0.0, 10.0)),
                Anchor::corner(Point::new(0.0, 0.1)),
            ],
            false,
        ));
        let counts = repair_path(&mut open_sq, opts(0.25, 0.0, 0.0, 0.0))
            .unwrap()
            .counts;
        assert_eq!(counts.closed_contours, 1);
        assert!(open_sq.subpaths[0].closed);
    }

    #[test]
    fn repair_closes_two_node_curve_without_losing_handles() {
        let a = Anchor {
            p: Point::new(0.0, 0.0),
            h_in: Point::new(0.0, 0.0),
            h_out: Point::new(0.0, 10.0),
            kind: AnchorKind::Corner,
        };
        let b = Anchor {
            p: Point::new(0.1, 0.0),
            h_in: Point::new(10.0, 10.0),
            h_out: Point::new(0.1, -2.0),
            kind: AnchorKind::Corner,
        };
        let mut curve = PathData::single(SubPath::new(vec![a, b], false));
        let counts = repair_path(&mut curve, opts(0.25, 0.0, 0.0, 0.0))
            .unwrap()
            .counts;
        assert_eq!(counts.closed_contours, 1);
        let sp = &curve.subpaths[0];
        assert!(sp.closed);
        assert_eq!(sp.anchors.len(), 2);
        assert_eq!(sp.anchors[0].h_out, Point::new(0.0, 10.0));
        assert_eq!(sp.anchors[1].h_in, Point::new(10.0, 10.0));
        assert_eq!(sp.anchors[1].h_out, sp.anchors[1].p);
    }

    #[test]
    fn repair_removes_duplicates_without_destroying_curved_loop_or_creating_ghost_handles() {
        // Closed teardrop whose two ends are very close but separated by large curve handles.
        let mut petal = PathData::single(SubPath::new(
            vec![
                Anchor {
                    p: Point::new(0.0, 0.0),
                    h_in: Point::new(-10.0, 10.0),
                    h_out: Point::new(10.0, 10.0),
                    kind: AnchorKind::Corner,
                },
                Anchor::corner(Point::new(0.01, 0.0)),
            ],
            true,
        ));
        let counts = repair_path(&mut petal, opts(0.0, 0.05, 0.0, 0.0))
            .unwrap()
            .counts;
        assert_eq!(counts.removed_duplicates, 0);
        assert_eq!(petal.subpaths[0].anchors.len(), 2);

        // Straight-first representation of the same 2-anchor teardrop must survive default repair.
        let mut straight_first = PathData::single(SubPath::new(
            vec![
                Anchor {
                    p: Point::new(0.0, 0.0),
                    h_in: Point::new(-10.0, 10.0),
                    h_out: Point::new(0.0, 0.0),
                    kind: AnchorKind::Corner,
                },
                Anchor {
                    p: Point::new(0.01, 0.0),
                    h_in: Point::new(0.01, 0.0),
                    h_out: Point::new(10.0, 10.0),
                    kind: AnchorKind::Corner,
                },
            ],
            true,
        ));
        let counts = repair_path(&mut straight_first, PathRepairOptions::default())
            .unwrap()
            .counts;
        assert_eq!(counts.removed_duplicates, 0);
        assert_eq!(counts.dropped_loops, 0);
        assert_eq!(straight_first.subpaths.len(), 1);
        assert_eq!(straight_first.subpaths[0].anchors.len(), 2);

        // Consecutive duplicate where incoming node has no out handle must not invent one.
        let mut path = PathData::single(SubPath::new(
            vec![
                Anchor::corner(Point::new(0.0, 0.0)),
                Anchor::corner(Point::new(10.0, 0.0)),
                Anchor::corner(Point::new(10.02, 0.0)),
                Anchor::corner(Point::new(10.0, 10.0)),
            ],
            false,
        ));
        let counts = repair_path(&mut path, opts(0.0, 0.05, 0.0, 0.0))
            .unwrap()
            .counts;
        assert_eq!(counts.removed_duplicates, 1);
        assert_eq!(path.subpaths[0].anchors.len(), 3);
        let mid = path.subpaths[0].anchors[1];
        assert!(!mid.has_out(), "must not create a ghost outgoing handle");
    }

    #[test]
    fn repair_bounds_drift_on_close_spaced_staircase() {
        let anchors: Vec<Anchor> = (0..10)
            .map(|i| Anchor::corner(Point::new(i as f64 * 0.04, 0.0)))
            .collect();
        let mut path = PathData::single(SubPath::new(anchors, false));
        let counts = repair_path(&mut path, opts(0.0, 0.05, 0.0, 0.0))
            .unwrap()
            .counts;
        assert!(counts.removed_duplicates > 0);
        assert!(
            path.subpaths[0].anchors.len() >= 5,
            "comparing against kept.last() prevents collapsing the entire staircase"
        );
    }

    #[test]
    fn repair_handles_straddling_seam_duplicates_idempotently() {
        let mut closed = PathData::single(SubPath::new(
            vec![
                Anchor::corner(Point::new(0.0, 0.0)),
                Anchor::corner(Point::new(10.0, 0.0)),
                Anchor::corner(Point::new(10.0, 10.0)),
                Anchor::corner(Point::new(0.0, 10.0)),
                Anchor::corner(Point::new(0.02, 0.0)),
            ],
            true,
        ));
        let first = repair_path(&mut closed, PathRepairOptions::default())
            .unwrap()
            .counts;
        assert_eq!(first.removed_duplicates, 1);
        assert_eq!(closed.subpaths[0].anchors.len(), 4);
        let second = repair_path(&mut closed, PathRepairOptions::default())
            .unwrap()
            .counts;
        assert_eq!(second.total(), 0);
    }

    #[test]
    fn repair_merges_collinear_runs_including_closed_seam_and_preserves_curves() {
        // Rectangle starting at the midpoint of its bottom edge.
        let mut rect = PathData::single(SubPath::new(
            vec![
                Anchor::corner(Point::new(5.0, 0.0)),
                Anchor::corner(Point::new(10.0, 0.0)),
                Anchor::corner(Point::new(10.0, 10.0)),
                Anchor::corner(Point::new(0.0, 10.0)),
                Anchor::corner(Point::new(0.0, 0.0)),
            ],
            true,
        ));
        let counts = repair_path(&mut rect, opts(0.0, 0.0, 1.0, 0.0))
            .unwrap()
            .counts;
        assert_eq!(counts.merged_collinear, 1);
        assert_eq!(rect.subpaths[0].anchors.len(), 4);

        // D-shape: split straight left edge plus a curved right arc stays curved with 2 anchors.
        let mut d_shape = PathData::single(SubPath::new(
            vec![
                Anchor {
                    p: Point::new(0.0, 0.0),
                    h_in: Point::new(0.0, 0.0),
                    h_out: Point::new(8.0, 0.0),
                    kind: AnchorKind::Corner,
                },
                Anchor {
                    p: Point::new(0.0, 10.0),
                    h_in: Point::new(8.0, 10.0),
                    h_out: Point::new(0.0, 10.0),
                    kind: AnchorKind::Corner,
                },
                Anchor::corner(Point::new(0.0, 5.0)),
            ],
            true,
        ));
        let counts = repair_path(&mut d_shape, opts(0.0, 0.0, 1.0, 0.0))
            .unwrap()
            .counts;
        assert_eq!(counts.merged_collinear, 1);
        assert_eq!(d_shape.subpaths[0].anchors.len(), 2);
        assert_eq!(d_shape.subpaths[0].anchors[0].h_out, Point::new(8.0, 0.0));
        assert_eq!(d_shape.subpaths[0].anchors[1].h_in, Point::new(8.0, 10.0));
    }

    #[test]
    fn repair_keeps_polygonal_circle_and_hairpin_intact() {
        let sides = 360usize;
        let circle: Vec<Anchor> = (0..sides)
            .map(|i| {
                let t = i as f64 / sides as f64 * std::f64::consts::TAU;
                Anchor::corner(Point::new(t.cos() * 20.0, t.sin() * 20.0))
            })
            .collect();
        let mut path = PathData::single(SubPath::new(circle, true));
        let counts = repair_path(&mut path, opts(0.0, 0.0, 1.5, 0.0))
            .unwrap()
            .counts;
        assert!(
            path.subpaths[0].anchors.len() >= 180,
            "cumulative run check prevents collapsing a polygonal circle: merged {}",
            counts.merged_collinear
        );

        let mut hairpin = PathData::single(SubPath::new(
            vec![
                Anchor::corner(Point::new(0.0, 0.0)),
                Anchor::corner(Point::new(10.0, 0.0)),
                Anchor::corner(Point::new(0.0, 0.0)),
            ],
            false,
        ));
        let counts = repair_path(&mut hairpin, opts(0.0, 0.0, 45.0, 0.0))
            .unwrap()
            .counts;
        assert_eq!(counts.merged_collinear, 0);
        assert_eq!(hairpin.subpaths[0].anchors.len(), 3);
    }

    #[test]
    fn repair_drops_tiny_closed_loops_using_bezier_area_and_keeps_open_lines() {
        let speck = SubPath::polyline(
            &[
                Point::new(0.0, 0.0),
                Point::new(0.2, 0.0),
                Point::new(0.2, 0.2),
                Point::new(0.0, 0.2),
            ],
            true,
        );
        // Two-anchor curved loop whose control-point polygon would be degenerate if flattened
        // naively, but whose exact Bezier area is well above 0.25 mm^2.
        let lens = SubPath::new(
            vec![
                Anchor {
                    p: Point::new(5.0, 5.0),
                    h_in: Point::new(5.0, 8.0),
                    h_out: Point::new(5.0, 2.0),
                    kind: AnchorKind::Smooth,
                },
                Anchor {
                    p: Point::new(10.0, 5.0),
                    h_in: Point::new(10.0, 2.0),
                    h_out: Point::new(10.0, 8.0),
                    kind: AnchorKind::Smooth,
                },
            ],
            true,
        );
        let score_line = SubPath::polyline(&[Point::new(0.0, 20.0), Point::new(30.0, 20.0)], false);
        let mut path = PathData::new(vec![speck, lens, score_line]);
        let counts = repair_path(&mut path, opts(0.0, 0.0, 0.0, 0.25))
            .unwrap()
            .counts;
        assert_eq!(counts.dropped_loops, 1);
        assert_eq!(path.subpaths.len(), 2);
        assert!(path.subpaths[0].closed);
        assert!(!path.subpaths[1].closed);
    }

    #[test]
    fn repair_is_strictly_idempotent() {
        let mut path = PathData::new(vec![
            SubPath::new(
                vec![
                    Anchor::corner(Point::new(0.0, 0.0)),
                    Anchor::corner(Point::new(5.0, 0.0)),
                    Anchor::corner(Point::new(5.02, 0.0)),
                    Anchor::corner(Point::new(10.0, 0.0)),
                    Anchor::corner(Point::new(10.0, 10.0)),
                    Anchor::corner(Point::new(0.0, 10.0)),
                    Anchor::corner(Point::new(0.0, 0.1)),
                ],
                false,
            ),
            SubPath::polyline(
                &[
                    Point::new(20.0, 0.0),
                    Point::new(20.1, 0.0),
                    Point::new(20.1, 0.1),
                    Point::new(20.0, 0.1),
                ],
                true,
            ),
        ]);
        let first = repair_path(&mut path, PathRepairOptions::default())
            .unwrap()
            .counts;
        assert!(first.total() > 0);
        let snapshot = path.clone();
        let second = repair_path(&mut path, PathRepairOptions::default())
            .unwrap()
            .counts;
        assert_eq!(second.total(), 0);
        assert_eq!(path, snapshot);
    }

    #[test]
    fn repair_closes_open_contour_with_dead_outer_handles_idempotently() {
        let mut path = PathData::single(SubPath::new(
            vec![
                Anchor {
                    p: Point::new(0.0, 0.0),
                    h_in: Point::new(-5.0, -5.0),
                    h_out: Point::new(3.0, 0.0),
                    kind: AnchorKind::Corner,
                },
                Anchor::corner(Point::new(10.0, 0.0)),
                Anchor::corner(Point::new(10.0, 10.0)),
                Anchor {
                    p: Point::new(0.02, 0.0),
                    h_in: Point::new(0.0, 4.0),
                    h_out: Point::new(5.0, 5.0),
                    kind: AnchorKind::Corner,
                },
            ],
            false,
        ));
        let first = repair_path(&mut path, PathRepairOptions::default())
            .unwrap()
            .counts;
        assert_eq!(first.closed_contours, 1);
        assert_eq!(first.removed_duplicates, 0);
        let sp = &path.subpaths[0];
        assert!(sp.closed);
        assert_eq!(sp.anchors.len(), 3);
        assert_eq!(sp.anchors[0].h_in, Point::new(0.0, 4.0));
        assert_eq!(sp.anchors[0].h_out, Point::new(3.0, 0.0));
        let snapshot = path.clone();
        let second = repair_path(&mut path, PathRepairOptions::default())
            .unwrap()
            .counts;
        assert_eq!(second.total(), 0);
        assert_eq!(path, snapshot);
    }

    #[test]
    fn repair_with_drop_tiny_loops_disabled_does_not_report_dropped_loops() {
        let mut single_node = PathData::single(SubPath::new(
            vec![Anchor::corner(Point::new(1.0, 2.0))],
            false,
        ));
        let counts = repair_path(&mut single_node, opts(0.0, 0.05, 0.0, 0.0))
            .unwrap()
            .counts;
        assert_eq!(counts.dropped_loops, 0);
        assert_eq!(single_node.subpaths.len(), 1);
        assert_eq!(single_node.subpaths[0].anchors.len(), 1);

        let mut short_open = PathData::single(SubPath::new(
            vec![
                Anchor::corner(Point::new(0.0, 0.0)),
                Anchor::corner(Point::new(0.02, 0.0)),
            ],
            false,
        ));
        let counts = repair_path(&mut short_open, opts(0.0, 0.05, 0.0, 0.0))
            .unwrap()
            .counts;
        assert_eq!(counts.removed_duplicates, 0);
        assert_eq!(counts.dropped_loops, 0);
        assert_eq!(short_open.subpaths.len(), 1);
        assert_eq!(short_open.subpaths[0].anchors.len(), 2);

        let counts = repair_path(&mut short_open, PathRepairOptions::default())
            .unwrap()
            .counts;
        assert_eq!(counts.removed_duplicates, 0);
        assert_eq!(counts.dropped_loops, 0);
        assert_eq!(short_open.subpaths.len(), 1);
        assert_eq!(short_open.subpaths[0].anchors.len(), 2);

        let mut three_node_open = PathData::single(SubPath::new(
            vec![
                Anchor::corner(Point::new(0.0, 0.0)),
                Anchor::corner(Point::new(0.01, 0.0)),
                Anchor::corner(Point::new(0.02, 0.0)),
            ],
            false,
        ));
        let counts = repair_path(&mut three_node_open, opts(0.0, 0.05, 0.0, 0.0))
            .unwrap()
            .counts;
        assert_eq!(counts.removed_duplicates, 1);
        assert_eq!(counts.dropped_loops, 0);
        assert_eq!(three_node_open.subpaths.len(), 1);
        assert_eq!(three_node_open.subpaths[0].anchors.len(), 2);
    }

    #[test]
    fn repair_keeps_self_intersecting_bowtie_and_drops_collapsed_slit() {
        // 10 x 10 mm bowtie: two 25 mm^2 lobes whose signed areas cancel to 0.
        let mut bowtie = PathData::single(SubPath::polyline(
            &[
                Point::new(0.0, 0.0),
                Point::new(10.0, 10.0),
                Point::new(0.0, 10.0),
                Point::new(10.0, 0.0),
            ],
            true,
        ));
        assert!(bowtie.subpaths[0].signed_area().abs() < 1e-6);
        let counts = repair_path(&mut bowtie, PathRepairOptions::default())
            .unwrap()
            .counts;
        assert_eq!(counts.dropped_loops, 0);
        assert_eq!(bowtie.subpaths.len(), 1);

        // Curved figure-8 symmetric across y = 5 so net signed area cancels to 0.
        let mut fig8 = PathData::single(SubPath::new(
            vec![
                Anchor {
                    p: Point::new(0.0, 0.0),
                    h_in: Point::new(0.0, 0.0),
                    h_out: Point::new(4.0, 0.0),
                    kind: AnchorKind::Corner,
                },
                Anchor {
                    p: Point::new(10.0, 10.0),
                    h_in: Point::new(6.0, 10.0),
                    h_out: Point::new(10.0, 10.0),
                    kind: AnchorKind::Corner,
                },
                Anchor {
                    p: Point::new(0.0, 10.0),
                    h_in: Point::new(0.0, 10.0),
                    h_out: Point::new(4.0, 10.0),
                    kind: AnchorKind::Corner,
                },
                Anchor {
                    p: Point::new(10.0, 0.0),
                    h_in: Point::new(6.0, 0.0),
                    h_out: Point::new(10.0, 0.0),
                    kind: AnchorKind::Corner,
                },
            ],
            true,
        ));
        assert!(fig8.subpaths[0].signed_area().abs() < 1e-6);
        let counts = repair_path(&mut fig8, PathRepairOptions::default())
            .unwrap()
            .counts;
        assert_eq!(counts.dropped_loops, 0);
        assert_eq!(fig8.subpaths.len(), 1);

        // Tiny 0.4 x 0.4 mm bowtie: total enclosed area is 0.08 mm^2 (< 0.25).
        let mut tiny_bowtie = PathData::single(SubPath::polyline(
            &[
                Point::new(0.0, 0.0),
                Point::new(0.4, 0.4),
                Point::new(0.0, 0.4),
                Point::new(0.4, 0.0),
            ],
            true,
        ));
        let counts = repair_path(&mut tiny_bowtie, PathRepairOptions::default())
            .unwrap()
            .counts;
        assert_eq!(counts.dropped_loops, 1);
        assert!(tiny_bowtie.subpaths.is_empty());

        // Collapsed diagonal slit: large bounding box (100 mm^2) but 0 actual area.
        let mut slit = PathData::single(SubPath::polyline(
            &[Point::new(0.0, 0.0), Point::new(10.0, 10.0)],
            true,
        ));
        let counts = repair_path(&mut slit, PathRepairOptions::default())
            .unwrap()
            .counts;
        assert_eq!(counts.dropped_loops, 1);
        assert!(slit.subpaths.is_empty());
    }

    #[test]
    fn repair_keeps_polygonal_circle_intact_at_larger_angle_and_is_idempotent() {
        for sides in [360usize, 362usize, 720usize] {
            let circle: Vec<Anchor> = (0..sides)
                .map(|i| {
                    let t = i as f64 / sides as f64 * std::f64::consts::TAU;
                    Anchor::corner(Point::new(t.cos() * 20.0, t.sin() * 20.0))
                })
                .collect();
            let mut path = PathData::single(SubPath::new(circle, true));
            let first = repair_path(&mut path, opts(0.0, 0.0, 5.0, 0.0))
                .unwrap()
                .counts;
            assert!(
                path.subpaths[0].anchors.len() >= 36,
                "sides={sides} collapsed too far: len={}, merged={}",
                path.subpaths[0].anchors.len(),
                first.merged_collinear
            );
            let snapshot = path.clone();
            let second = repair_path(&mut path, opts(0.0, 0.0, 5.0, 0.0))
                .unwrap()
                .counts;
            assert_eq!(second.total(), 0, "sides={sides} must be idempotent");
            assert_eq!(path, snapshot);
        }
    }

    #[test]
    fn repair_smallest_open_gap_ignores_isolated_lines_and_closed_contours() {
        let straight_line = SubPath::polyline(&[Point::new(0.0, 0.0), Point::new(5.0, 0.0)], false);
        let closed_sq = SubPath::polyline(
            &[
                Point::new(0.0, 0.0),
                Point::new(10.0, 0.0),
                Point::new(10.0, 10.0),
                Point::new(0.0, 10.0),
            ],
            true,
        );
        let path = PathData::new(vec![straight_line, closed_sq]);
        assert_eq!(smallest_open_gap_mm(&path), None);

        let arc = SubPath::new(
            vec![
                Anchor {
                    p: Point::new(0.0, 0.0),
                    h_in: Point::new(0.0, 0.0),
                    h_out: Point::new(0.0, 10.0),
                    kind: AnchorKind::Corner,
                },
                Anchor {
                    p: Point::new(4.2, 0.0),
                    h_in: Point::new(4.2, 10.0),
                    h_out: Point::new(4.2, 0.0),
                    kind: AnchorKind::Corner,
                },
            ],
            false,
        );
        assert!(
            smallest_open_gap_mm(&PathData::single(arc.clone()))
                .is_some_and(|g| (g - 4.2).abs() < 1e-6)
        );

        let open_poly = SubPath::polyline(
            &[
                Point::new(0.0, 0.0),
                Point::new(20.0, 0.0),
                Point::new(20.0, 20.0),
                Point::new(0.0, 20.0),
                Point::new(0.0, 2.5),
            ],
            false,
        );
        let multi = PathData::new(vec![arc, open_poly]);
        assert!(smallest_open_gap_mm(&multi).is_some_and(|g| (g - 2.5).abs() < 1e-6));
    }

    #[test]
    fn repair_keeps_narrow_closed_triangle_and_is_idempotent() {
        // Open 4-anchor polyline that closes to a 2 mm^2 triangle after popping (-0.04, 0).
        let mut open_four = PathData::single(SubPath::polyline(
            &[
                Point::new(0.0, 0.0),
                Point::new(10.0, 100.0),
                Point::new(0.04, 0.0),
                Point::new(-0.04, 0.0),
            ],
            false,
        ));
        let first = repair_path(&mut open_four, PathRepairOptions::default())
            .unwrap()
            .counts;
        assert_eq!(first.closed_contours, 1);
        assert_eq!(first.dropped_loops, 0);
        assert_eq!(open_four.subpaths.len(), 1);
        assert_eq!(open_four.subpaths[0].anchors.len(), 3);
        assert!(open_four.subpaths[0].signed_area().abs() >= 1.9);
        let snapshot = open_four.clone();
        let second = repair_path(&mut open_four, PathRepairOptions::default())
            .unwrap()
            .counts;
        assert_eq!(second.total(), 0);
        assert_eq!(open_four, snapshot);

        // Open 3-anchor polyline with narrow 0.04 mm gap closes without collapsing to 2 anchors.
        let mut open_three = PathData::single(SubPath::polyline(
            &[
                Point::new(0.0, 0.0),
                Point::new(10.0, 100.0),
                Point::new(0.04, 0.0),
            ],
            false,
        ));
        let first = repair_path(&mut open_three, PathRepairOptions::default())
            .unwrap()
            .counts;
        assert_eq!(first.closed_contours, 1);
        assert_eq!(first.dropped_loops, 0);
        assert_eq!(open_three.subpaths.len(), 1);
        assert_eq!(open_three.subpaths[0].anchors.len(), 3);
        let snapshot = open_three.clone();
        let second = repair_path(&mut open_three, PathRepairOptions::default())
            .unwrap()
            .counts;
        assert_eq!(second.total(), 0);
        assert_eq!(open_three, snapshot);

        // Closed 3-anchor narrow triangles in all 3 vertex rotations stay intact with 0 changes.
        let tri = [
            Point::new(0.0, 0.0),
            Point::new(10.0, 100.0),
            Point::new(0.04, 0.0),
        ];
        for rot in 0..3 {
            let rotated = [tri[rot], tri[(rot + 1) % 3], tri[(rot + 2) % 3]];
            let mut path = PathData::single(SubPath::polyline(&rotated, true));
            let counts = repair_path(&mut path, PathRepairOptions::default())
                .unwrap()
                .counts;
            assert_eq!(counts.total(), 0, "rotation {rot} must stay untouched");
            assert_eq!(path.subpaths.len(), 1);
            assert_eq!(path.subpaths[0].anchors.len(), 3);
        }

        // Closed 3-anchor narrow triangle with a tiny 0.001 mm handle on (0, 0) must not drop.
        let mut tiny_handle_tri = PathData::single(SubPath::new(
            vec![
                Anchor {
                    p: Point::new(0.0, 0.0),
                    h_in: Point::new(0.0, 0.0),
                    h_out: Point::new(0.001, 0.0),
                    kind: AnchorKind::Corner,
                },
                Anchor::corner(Point::new(10.0, 100.0)),
                Anchor::corner(Point::new(0.04, 0.0)),
            ],
            true,
        ));
        let counts = repair_path(&mut tiny_handle_tri, PathRepairOptions::default())
            .unwrap()
            .counts;
        assert_eq!(counts.total(), 0);
        assert_eq!(tiny_handle_tri.subpaths.len(), 1);
        assert_eq!(tiny_handle_tri.subpaths[0].anchors.len(), 3);

        // Open 5-anchor trapezoid whose close exposes a seam duplicate stays idempotent.
        let mut open_five = PathData::single(SubPath::polyline(
            &[
                Point::new(0.0, 0.0),
                Point::new(10.0, 100.0),
                Point::new(20.0, 100.0),
                Point::new(0.04, 0.0),
                Point::new(-0.04, 0.0),
            ],
            false,
        ));
        let first = repair_path(&mut open_five, PathRepairOptions::default())
            .unwrap()
            .counts;
        assert_eq!(first.closed_contours, 1);
        assert_eq!(first.removed_duplicates, 1);
        assert_eq!(open_five.subpaths.len(), 1);
        assert_eq!(open_five.subpaths[0].anchors.len(), 3);
        let snapshot = open_five.clone();
        let second = repair_path(&mut open_five, PathRepairOptions::default())
            .unwrap()
            .counts;
        assert_eq!(second.total(), 0);
        assert_eq!(open_five, snapshot);
    }

    #[test]
    fn repair_preserves_closed_single_cubic_loop_and_drops_tiny_one() {
        let mut bp = kurbo::BezPath::new();
        bp.move_to(Point::new(0.0, 0.0));
        bp.curve_to(
            Point::new(10.0, 10.0),
            Point::new(-10.0, 10.0),
            Point::new(0.0, 0.0),
        );
        bp.close_path();
        let mut loop_path = PathData::from_bezpath(&bp);
        assert_eq!(loop_path.subpaths.len(), 1);
        assert_eq!(loop_path.subpaths[0].anchors.len(), 1);

        let counts = repair_path(&mut loop_path, PathRepairOptions::default())
            .unwrap()
            .counts;
        assert_eq!(counts.total(), 0);
        assert_eq!(loop_path.subpaths.len(), 1);
        assert!((loop_path.subpaths[0].signed_area().abs() - 30.0).abs() < 1e-6);
        let roundtrip = loop_path.to_bezpath();
        assert!(!roundtrip.elements().is_empty());
        assert!(roundtrip.elements().iter().all(|el| match *el {
            kurbo::PathEl::MoveTo(p) | kurbo::PathEl::LineTo(p) => point_is_finite(p),
            kurbo::PathEl::QuadTo(a, b) => point_is_finite(a) && point_is_finite(b),
            kurbo::PathEl::CurveTo(a, b, c) =>
                point_is_finite(a) && point_is_finite(b) && point_is_finite(c),
            kurbo::PathEl::ClosePath => true,
        }));
        assert!((kurbo::Shape::area(&roundtrip).abs() - 30.0).abs() < 1e-6);

        let mut tiny_bp = kurbo::BezPath::new();
        tiny_bp.move_to(Point::new(0.0, 0.0));
        tiny_bp.curve_to(
            Point::new(0.2, 0.2),
            Point::new(-0.2, 0.2),
            Point::new(0.0, 0.0),
        );
        tiny_bp.close_path();
        let mut tiny_path = PathData::from_bezpath(&tiny_bp);
        let counts = repair_path(&mut tiny_path, PathRepairOptions::default())
            .unwrap()
            .counts;
        assert_eq!(counts.dropped_loops, 1);
        assert!(tiny_path.subpaths.is_empty());
    }

    #[test]
    fn repair_drops_multiply_wound_tiny_loops_by_filled_area() {
        // 0.4 x 0.4 mm square traversed twice: signed area 0.32 >= 0.25, bbox area 0.16 < 0.25.
        let mut double_sq = PathData::single(SubPath::polyline(
            &[
                Point::new(0.0, 0.0),
                Point::new(0.4, 0.0),
                Point::new(0.4, 0.4),
                Point::new(0.0, 0.4),
                Point::new(0.0, 0.0),
                Point::new(0.4, 0.0),
                Point::new(0.4, 0.4),
                Point::new(0.0, 0.4),
            ],
            true,
        ));
        assert!((double_sq.subpaths[0].signed_area().abs() - 0.32).abs() < 1e-6);
        let counts = repair_path(&mut double_sq, PathRepairOptions::default())
            .unwrap()
            .counts;
        assert_eq!(counts.dropped_loops, 1);
        assert!(double_sq.subpaths.is_empty());

        // Rotated 0.4 x 0.4 mm diamond traversed twice: signed area 0.32 >= 0.25 AND
        // bbox area 0.32 >= 0.25, but NonZero filled area is 0.16 < 0.25.
        let d = 0.4 / 2.0_f64.sqrt();
        let mut double_diamond = PathData::single(SubPath::polyline(
            &[
                Point::new(0.0, -d),
                Point::new(d, 0.0),
                Point::new(0.0, d),
                Point::new(-d, 0.0),
                Point::new(0.0, -d),
                Point::new(d, 0.0),
                Point::new(0.0, d),
                Point::new(-d, 0.0),
            ],
            true,
        ));
        assert!((double_diamond.subpaths[0].signed_area().abs() - 0.32).abs() < 1e-6);
        let counts = repair_path(&mut double_diamond, PathRepairOptions::default())
            .unwrap()
            .counts;
        assert_eq!(counts.dropped_loops, 1);
        assert!(double_diamond.subpaths.is_empty());

        // 10 x 10 mm square traversed twice: filled area 100.0 >= 0.25, must be retained.
        let mut double_large = PathData::single(SubPath::polyline(
            &[
                Point::new(0.0, 0.0),
                Point::new(10.0, 0.0),
                Point::new(10.0, 10.0),
                Point::new(0.0, 10.0),
                Point::new(0.0, 0.0),
                Point::new(10.0, 0.0),
                Point::new(10.0, 10.0),
                Point::new(0.0, 10.0),
            ],
            true,
        ));
        let counts = repair_path(&mut double_large, PathRepairOptions::default())
            .unwrap()
            .counts;
        assert_eq!(counts.dropped_loops, 0);
        assert_eq!(double_large.subpaths.len(), 1);
    }

    #[test]
    fn repair_preserves_extreme_aspect_ratio_and_drops_multiply_wound_extreme() {
        let only_area = opts(0.0, 0.0, 0.0, 0.25);

        // 1,000,000 x 0.0000005 mm rectangle: area 0.5 mm^2 >= 0.25, height below 1e-6 sweep tol.
        let mut thin_rect = PathData::single(SubPath::polyline(
            &[
                Point::new(0.0, 0.0),
                Point::new(1_000_000.0, 0.0),
                Point::new(1_000_000.0, 0.000_000_5),
                Point::new(0.0, 0.000_000_5),
            ],
            true,
        ));
        let counts = repair_path(&mut thin_rect, only_area).unwrap().counts;
        assert_eq!(counts.dropped_loops, 0);
        assert_eq!(thin_rect.subpaths.len(), 1);

        // Same rectangle shifted far from the origin (+1e9, +1e9).
        let mut far_rect = PathData::single(SubPath::polyline(
            &[
                Point::new(1e9, 1e9),
                Point::new(1e9 + 1_000_000.0, 1e9),
                Point::new(1e9 + 1_000_000.0, 1e9 + 0.000_000_5),
                Point::new(1e9, 1e9 + 0.000_000_5),
            ],
            true,
        ));
        let counts = repair_path(&mut far_rect, only_area).unwrap().counts;
        assert_eq!(counts.dropped_loops, 0);
        assert_eq!(far_rect.subpaths.len(), 1);

        // Multiply-wound extreme-aspect triangle: signed area 0.4 >= 0.25 and bbox area 0.4 >= 0.25,
        // but true NonZero filled area is 0.2 < 0.25.
        let mut double_thin_tri = PathData::single(SubPath::polyline(
            &[
                Point::new(0.0, 0.0),
                Point::new(1_000_000.0, 0.0),
                Point::new(1_000_000.0, 0.000_000_4),
                Point::new(0.0, 0.0),
                Point::new(1_000_000.0, 0.0),
                Point::new(1_000_000.0, 0.000_000_4),
            ],
            true,
        ));
        assert!((double_thin_tri.subpaths[0].signed_area().abs() - 0.4).abs() < 1e-6);
        let counts = repair_path(&mut double_thin_tri, only_area).unwrap().counts;
        assert_eq!(counts.dropped_loops, 1);
        assert!(double_thin_tri.subpaths.is_empty());
    }

    #[test]
    fn repair_preserves_thin_diagonal_strip_and_drops_slit() {
        let only_area = opts(0.0, 0.0, 0.0, 0.25);

        // Diagonal quadrilateral with area 0.8 mm^2 whose narrow thickness collapses if scaled
        // down to the unit square under a 1e-6 sweep floor.
        let mut diag_strip = PathData::single(SubPath::polyline(
            &[
                Point::new(0.0, 0.0),
                Point::new(1000.0, 1000.0),
                Point::new(999.9996, 1000.0004),
                Point::new(-0.0004, 0.0004),
            ],
            true,
        ));
        let counts = repair_path(&mut diag_strip, only_area).unwrap().counts;
        assert_eq!(counts.dropped_loops, 0);
        assert_eq!(diag_strip.subpaths.len(), 1);

        // Same thin diagonal strip shifted far from the origin (+1e9, +1e9).
        let mut far_diag_strip = PathData::single(SubPath::polyline(
            &[
                Point::new(1e9, 1e9),
                Point::new(1e9 + 1000.0, 1e9 + 1000.0),
                Point::new(1e9 + 999.9996, 1e9 + 1000.0004),
                Point::new(1e9 - 0.0004, 1e9 + 0.0004),
            ],
            true,
        ));
        let counts = repair_path(&mut far_diag_strip, only_area).unwrap().counts;
        assert_eq!(counts.dropped_loops, 0);
        assert_eq!(far_diag_strip.subpaths.len(), 1);

        // Collapsed zero-area diagonal slit must still be dropped.
        let mut slit = PathData::single(SubPath::polyline(
            &[Point::new(0.0, 0.0), Point::new(10.0, 10.0)],
            true,
        ));
        let counts = repair_path(&mut slit, only_area).unwrap().counts;
        assert_eq!(counts.dropped_loops, 1);
        assert!(slit.subpaths.is_empty());
    }

    #[test]
    fn repair_preserves_thin_rectangle_when_duplicate_fusion_would_drop_below_min_area() {
        let mut rect = PathData::single(SubPath::polyline(
            &[
                Point::new(0.0, 0.0),
                Point::new(0.04, 0.0),
                Point::new(0.04, 10.0),
                Point::new(0.0, 10.0),
            ],
            true,
        ));
        let first = repair_path(&mut rect, PathRepairOptions::default())
            .unwrap()
            .counts;
        assert_eq!(rect.subpaths.len(), 1);
        assert_eq!(rect.subpaths[0].anchors.len(), 4);
        assert_eq!(first.removed_duplicates, 0);
        assert_eq!(first.dropped_loops, 0);
        let second = repair_path(&mut rect, PathRepairOptions::default())
            .unwrap()
            .counts;
        assert_eq!(second.total(), 0);
    }

    #[test]
    fn repair_preserves_thin_rhombus_when_collinear_merge_would_drop_below_min_area() {
        let mut rhombus = PathData::single(SubPath::polyline(
            &[
                Point::new(0.0, 0.0),
                Point::new(5.0, 0.03),
                Point::new(10.0, 0.0),
                Point::new(5.0, -0.03),
            ],
            true,
        ));
        let first = repair_path(&mut rhombus, PathRepairOptions::default())
            .unwrap()
            .counts;
        assert_eq!(rhombus.subpaths.len(), 1);
        assert_eq!(rhombus.subpaths[0].anchors.len(), 4);
        assert_eq!(first.merged_collinear, 0);
        assert_eq!(first.dropped_loops, 0);
        let second = repair_path(&mut rhombus, PathRepairOptions::default())
            .unwrap()
            .counts;
        assert_eq!(second.total(), 0);
    }

    #[test]
    fn repair_closes_thin_open_contour_without_fusing_below_min_area() {
        let mut open = PathData::single(SubPath::polyline(
            &[
                Point::new(0.0, 0.0),
                Point::new(5.0, 0.0),
                Point::new(10.0, 0.08),
                Point::new(0.0, 0.04),
            ],
            false,
        ));
        let first = repair_path(&mut open, PathRepairOptions::default())
            .unwrap()
            .counts;
        assert_eq!(open.subpaths.len(), 1);
        assert!(open.subpaths[0].closed);
        assert_eq!(open.subpaths[0].anchors.len(), 4);
        assert_eq!(first.closed_contours, 1);
        assert_eq!(first.removed_duplicates, 0);
        assert_eq!(first.merged_collinear, 0);
        assert_eq!(first.dropped_loops, 0);
        let second = repair_path(&mut open, PathRepairOptions::default())
            .unwrap()
            .counts;
        assert_eq!(second.total(), 0);
    }

    #[test]
    fn repair_preserves_open_thin_contour_that_closes_above_min_area() {
        let mut open = PathData::single(SubPath::polyline(
            &[
                Point::new(0.0, 0.0),
                Point::new(0.04, 0.0),
                Point::new(0.04, 10.0),
                Point::new(0.0, 10.0),
                Point::new(0.0, 0.04),
            ],
            false,
        ));
        let first = repair_path(&mut open, PathRepairOptions::default())
            .unwrap()
            .counts;
        assert_eq!(open.subpaths.len(), 1);
        assert!(open.subpaths[0].closed);
        assert_eq!(first.closed_contours, 1);
        assert_eq!(first.dropped_loops, 0);
        assert!(closed_contour_meets_min_area(
            &open.subpaths[0],
            PathRepairOptions::default().min_area_mm2
        ));
        let after_first = open.clone();
        let second = repair_path(&mut open, PathRepairOptions::default())
            .unwrap()
            .counts;
        assert_eq!(second.total(), 0);
        assert_eq!(open, after_first);
    }

    #[test]
    fn repair_closed_thin_contour_with_seam_duplicate_is_idempotent() {
        let mut closed = PathData::single(SubPath::polyline(
            &[
                Point::new(0.0, 0.0),
                Point::new(0.04, 0.0),
                Point::new(0.04, 20.0),
                Point::new(0.0, 20.0),
                Point::new(0.02, 0.001),
            ],
            true,
        ));
        let first = repair_path(&mut closed, PathRepairOptions::default())
            .unwrap()
            .counts;
        assert_eq!(closed.subpaths.len(), 1);
        assert!(closed.subpaths[0].closed);
        assert_eq!(first.dropped_loops, 0);
        assert!(closed_contour_meets_min_area(
            &closed.subpaths[0],
            PathRepairOptions::default().min_area_mm2
        ));
        let after_first = closed.clone();
        let second = repair_path(&mut closed, PathRepairOptions::default())
            .unwrap()
            .counts;
        assert_eq!(second.total(), 0);
        assert_eq!(closed, after_first);
    }

    #[test]
    fn repair_keeps_multi_anchor_straight_open_line_open_and_excludes_from_smallest_gap() {
        let mut line = PathData::single(SubPath::polyline(
            &[
                Point::new(0.0, 0.0),
                Point::new(0.1, 0.0),
                Point::new(0.2, 0.0),
            ],
            false,
        ));
        assert_eq!(smallest_open_gap_mm(&line), None);
        let first = repair_path(&mut line, PathRepairOptions::default())
            .unwrap()
            .counts;
        assert_eq!(line.subpaths.len(), 1);
        assert!(!line.subpaths[0].closed);
        assert_eq!(line.subpaths[0].anchors.len(), 2);
        assert_eq!(first.closed_contours, 0);
        assert_eq!(first.merged_collinear, 1);
        assert_eq!(first.dropped_loops, 0);
        let after_first = line.clone();
        let second = repair_path(&mut line, PathRepairOptions::default())
            .unwrap()
            .counts;
        assert_eq!(second.total(), 0);
        assert_eq!(line, after_first);
    }

    #[test]
    fn repair_is_idempotent_after_collinear_merge_changes_area() {
        let mut path = PathData::single(SubPath::new(
            vec![
                Anchor::corner(Point::new(0.0, 0.0)),
                Anchor::corner(Point::new(0.04, 0.0)),
                Anchor::corner(Point::new(0.04, 14.0)),
                Anchor::corner(Point::new(0.0, 14.0)),
                Anchor::corner(Point::new(0.026, 7.0)),
            ],
            true,
        ));
        let first = repair_path(&mut path, PathRepairOptions::default())
            .unwrap()
            .counts;
        assert_eq!(path.subpaths.len(), 1);
        assert!(path.subpaths[0].closed);
        assert_eq!(first.dropped_loops, 0);
        assert!(closed_contour_meets_min_area(
            &path.subpaths[0],
            PathRepairOptions::default().min_area_mm2
        ));
        let after_first = path.clone();
        let second = repair_path(&mut path, PathRepairOptions::default())
            .unwrap()
            .counts;
        assert_eq!(second.total(), 0);
        assert_eq!(path, after_first);
    }

    #[test]
    fn repair_handles_dense_thin_closed_rectangle_quickly_and_idempotently() {
        let mut anchors = vec![
            Anchor::corner(Point::new(0.0, 0.0)),
            Anchor::corner(Point::new(0.04, 0.0)),
            Anchor::corner(Point::new(0.04, 10.0)),
            Anchor::corner(Point::new(0.0, 10.0)),
        ];
        for i in (1..500).rev() {
            anchors.push(Anchor::corner(Point::new(0.0, f64::from(i) * 0.02)));
        }
        let mut rect = PathData::single(SubPath::new(anchors, true));
        let first = repair_path(&mut rect, PathRepairOptions::default())
            .unwrap()
            .counts;
        assert_eq!(rect.subpaths.len(), 1);
        assert!(rect.subpaths[0].closed);
        assert_eq!(rect.subpaths[0].anchors.len(), 4);
        assert_eq!(first.dropped_loops, 0);
        assert!(first.removed_duplicates > 0);
        assert!(first.removed_duplicates + first.merged_collinear >= 490);
        assert!(closed_contour_meets_min_area(
            &rect.subpaths[0],
            PathRepairOptions::default().min_area_mm2
        ));
        let after_first = rect.clone();
        let second = repair_path(&mut rect, PathRepairOptions::default())
            .unwrap()
            .counts;
        assert_eq!(second.total(), 0);
        assert_eq!(rect, after_first);
    }
}
