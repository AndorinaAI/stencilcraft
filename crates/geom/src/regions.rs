//! Planar enclosed-region extraction for open, compound, or self-intersecting paths.
//!
//! Splits input paths at every segment crossing (after optional gap closing), welds
//! vertices within tolerance, prunes open degree-1 tails, traces minimal bounded
//! faces via half-edges, and groups nested faces into outer contours with holes.

use std::collections::{BTreeSet, HashMap, VecDeque};

use kurbo::{BezPath, PathEl, Point, Rect};

use crate::{
    DEFAULT_FLATTEN_STEPS, GeomError, Result, check_finite_mm, path_to_polylines, signed_area,
};

/// Maximum flattened segments accepted before refusing extraction.
pub const MAX_REGION_SEGMENTS: usize = 8_000;

/// Maximum recorded split points from intersections before refusing extraction.
pub const MAX_REGION_INTERSECTIONS: usize = 20_000;

/// Maximum extracted enclosed regions returned by one call.
pub const MAX_EXTRACTED_REGIONS: usize = 1_024;

/// Default vertex welding and crossing tolerance, in millimetres.
pub const DEFAULT_MERGE_TOL_MM: f64 = 1e-3;

/// Options controlling enclosed-region extraction.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RegionOptions {
    /// Maximum gap (mm) to bridge from open endpoints to nearby endpoints or segments.
    /// Zero disables gap closing.
    pub close_gap_mm: f64,
    /// Flattening samples per Bézier segment (clamped to `2..=64`).
    pub flatten_steps: usize,
    /// Minimum net region area (mm²) to keep.
    pub min_area_mm2: f64,
}

impl Default for RegionOptions {
    fn default() -> Self {
        Self {
            close_gap_mm: 0.0,
            flatten_steps: DEFAULT_FLATTEN_STEPS,
            min_area_mm2: 1e-3,
        }
    }
}

/// One atomic enclosed region: a counter-clockwise outer ring and zero or more
/// clockwise hole rings (all stored without repeating the start vertex).
#[derive(Debug, Clone, PartialEq)]
pub struct ExtractedRegion {
    pub outer: Vec<Point>,
    pub holes: Vec<Vec<Point>>,
    pub area_mm2: f64,
}

impl ExtractedRegion {
    /// Convert this region into a closed [`BezPath`] (outer CCW, holes CW).
    pub fn to_bez_path(&self) -> BezPath {
        let mut path = BezPath::new();
        push_ring(&mut path, &self.outer);
        for hole in &self.holes {
            push_ring(&mut path, hole);
        }
        path
    }

    /// Whether `point` lies inside `outer` and outside every hole.
    pub fn contains_point(&self, point: Point) -> bool {
        if !(point.x.is_finite() && point.y.is_finite()) {
            return false;
        }
        if !point_in_polygon(point, &self.outer) {
            return false;
        }
        !self.holes.iter().any(|hole| point_in_polygon(point, hole))
    }

    /// Axis-aligned bounding box of `outer`, or `None` if empty.
    pub fn bounds(&self) -> Option<Rect> {
        crate::bounds_of_points(&self.outer)
    }
}

fn push_ring(path: &mut BezPath, ring: &[Point]) {
    let Some((first, rest)) = ring.split_first() else {
        return;
    };
    path.move_to(*first);
    for point in rest {
        path.line_to(*point);
    }
    path.close_path();
}

/// Extract all minimal enclosed regions formed by `paths` (including self-intersections
/// and intersections between different paths).
pub fn extract_enclosed_regions(
    paths: &[&BezPath],
    options: RegionOptions,
) -> Result<Vec<ExtractedRegion>> {
    if !options.close_gap_mm.is_finite() || !(0.0..=500.0).contains(&options.close_gap_mm) {
        return Err(GeomError(
            "close_gap_mm must be finite and between 0 and 500".to_string(),
        ));
    }
    if !options.min_area_mm2.is_finite() || options.min_area_mm2 < 0.0 {
        return Err(GeomError(
            "min_area_mm2 must be finite and non-negative".to_string(),
        ));
    }
    for path in paths {
        validate_path_finite(path)?;
    }

    let steps = options.flatten_steps.clamp(2, 64);
    let mut segments = collect_segments(paths, steps, options.close_gap_mm)?;
    if segments.is_empty() {
        return Ok(Vec::new());
    }
    if segments.len() > MAX_REGION_SEGMENTS {
        return Err(GeomError(format!(
            "too many segments ({} > {MAX_REGION_SEGMENTS})",
            segments.len()
        )));
    }

    let splits = find_segment_splits(&segments, DEFAULT_MERGE_TOL_MM)?;
    let split_segs = split_segments(&segments, &splits);
    segments.clear();
    let (vertices, edges) = build_welded_graph(&split_segs, DEFAULT_MERGE_TOL_MM);
    let active_edges = prune_degree_one_tails(vertices.len(), &edges);
    if active_edges.is_empty() {
        return Ok(Vec::new());
    }

    let faces = extract_minimal_faces(&vertices, &active_edges)?;
    if faces.is_empty() {
        return Ok(Vec::new());
    }

    let mut regions = build_region_hierarchy(faces, options.min_area_mm2);
    regions.sort_by(|a, b| {
        let ba = a.bounds().unwrap_or(Rect::ZERO);
        let bb = b.bounds().unwrap_or(Rect::ZERO);
        ba.y0
            .total_cmp(&bb.y0)
            .then_with(|| ba.x0.total_cmp(&bb.x0))
            .then_with(|| a.area_mm2.total_cmp(&b.area_mm2))
    });
    Ok(regions)
}

/// Return the smallest enclosed region containing `point`, if any.
pub fn region_at_point(
    paths: &[&BezPath],
    point: Point,
    options: RegionOptions,
) -> Result<Option<ExtractedRegion>> {
    check_finite_mm(point.x, "point x")?;
    check_finite_mm(point.y, "point y")?;
    let regions = extract_enclosed_regions(paths, options)?;
    Ok(regions
        .into_iter()
        .filter(|region| region.contains_point(point))
        .min_by(|a, b| a.area_mm2.total_cmp(&b.area_mm2)))
}

fn validate_path_finite(path: &BezPath) -> Result<()> {
    for el in path.elements() {
        match *el {
            PathEl::MoveTo(p) | PathEl::LineTo(p) => {
                check_finite_mm(p.x, "path x")?;
                check_finite_mm(p.y, "path y")?;
            }
            PathEl::QuadTo(c, p) => {
                check_finite_mm(c.x, "quad control x")?;
                check_finite_mm(c.y, "quad control y")?;
                check_finite_mm(p.x, "quad end x")?;
                check_finite_mm(p.y, "quad end y")?;
            }
            PathEl::CurveTo(c1, c2, p) => {
                check_finite_mm(c1.x, "curve control1 x")?;
                check_finite_mm(c1.y, "curve control1 y")?;
                check_finite_mm(c2.x, "curve control2 x")?;
                check_finite_mm(c2.y, "curve control2 y")?;
                check_finite_mm(p.x, "curve end x")?;
                check_finite_mm(p.y, "curve end y")?;
            }
            PathEl::ClosePath => {}
        }
    }
    Ok(())
}

#[derive(Clone, Copy)]
struct RawSegment {
    a: Point,
    b: Point,
    polyline: usize,
    index: usize,
    arc_start: f64,
    length: f64,
}

#[derive(Clone, Copy)]
struct OpenEndpoint {
    point: Point,
    polyline: usize,
    index: usize,
    arc_pos: f64,
}

fn collect_segments(
    paths: &[&BezPath],
    steps: usize,
    close_gap_mm: f64,
) -> Result<Vec<(Point, Point)>> {
    let mut raw: Vec<RawSegment> = Vec::new();
    let mut open_ends: Vec<OpenEndpoint> = Vec::new();
    let mut poly_id = 0usize;

    for path in paths {
        for pl in path_to_polylines(path, steps) {
            if pl.points.len() < 2 {
                continue;
            }
            let start_seg = raw.len();
            let mut local_idx = 0usize;
            let mut arc = 0.0f64;
            for pair in pl.points.windows(2) {
                let (a, b) = (pair[0], pair[1]);
                let length = a.distance(b);
                if length > DEFAULT_MERGE_TOL_MM {
                    raw.push(RawSegment {
                        a,
                        b,
                        polyline: poly_id,
                        index: local_idx,
                        arc_start: arc,
                        length,
                    });
                    arc += length;
                    local_idx += 1;
                }
            }
            if pl.closed {
                if let (Some(&last), Some(&first)) = (pl.points.last(), pl.points.first()) {
                    let length = last.distance(first);
                    if length > DEFAULT_MERGE_TOL_MM {
                        raw.push(RawSegment {
                            a: last,
                            b: first,
                            polyline: poly_id,
                            index: local_idx,
                            arc_start: arc,
                            length,
                        });
                    }
                }
            } else if raw.len() > start_seg
                && let (Some(first_seg), Some(last_seg)) = (raw.get(start_seg), raw.last())
            {
                let start_pt = first_seg.a;
                let end_pt = last_seg.b;
                if start_pt.distance(end_pt) > DEFAULT_MERGE_TOL_MM {
                    open_ends.push(OpenEndpoint {
                        point: start_pt,
                        polyline: poly_id,
                        index: first_seg.index,
                        arc_pos: 0.0,
                    });
                    open_ends.push(OpenEndpoint {
                        point: end_pt,
                        polyline: poly_id,
                        index: last_seg.index.saturating_add(1),
                        arc_pos: arc,
                    });
                }
            }
            if raw.len() > MAX_REGION_SEGMENTS {
                return Err(GeomError(format!(
                    "too many segments ({} > {MAX_REGION_SEGMENTS})",
                    raw.len()
                )));
            }
            poly_id += 1;
        }
    }

    let mut out: Vec<(Point, Point)> = raw.iter().map(|s| (s.a, s.b)).collect();
    if close_gap_mm > 0.0 && !open_ends.is_empty() {
        let mut bridges: Vec<(Point, Point)> = Vec::new();
        for (ei, end) in open_ends.iter().enumerate() {
            let touches_other_end = open_ends.iter().enumerate().any(|(ej, other)| {
                ei != ej
                    && !(end.polyline == other.polyline && end.index.abs_diff(other.index) < 2)
                    && end.point.distance(other.point) <= DEFAULT_MERGE_TOL_MM
            });
            let touches_other_seg = raw.iter().any(|seg| {
                !(end.polyline == seg.polyline
                    && (end.index == seg.index || end.index == seg.index.saturating_add(1)))
                    && project_point_to_segment(end.point, seg.a, seg.b).1 <= DEFAULT_MERGE_TOL_MM
            });
            if touches_other_end || touches_other_seg {
                continue;
            }
            let mut best_end: Option<(f64, Point)> = None;
            for (ej, other) in open_ends.iter().enumerate() {
                if ei == ej {
                    continue;
                }
                let d = end.point.distance(other.point);
                if d <= DEFAULT_MERGE_TOL_MM || d > close_gap_mm {
                    continue;
                }
                if end.polyline == other.polyline && end.index.abs_diff(other.index) < 2 {
                    continue;
                }
                if best_end.is_none_or(|(best_d, _)| d < best_d) {
                    best_end = Some((d, other.point));
                }
            }
            let mut best_seg: Option<(f64, Point)> = None;
            for seg in &raw {
                let (proj, d, t) = project_point_to_segment(end.point, seg.a, seg.b);
                if d <= DEFAULT_MERGE_TOL_MM || d > close_gap_mm {
                    continue;
                }
                if end.polyline == seg.polyline
                    && (end.index == seg.index
                        || end.index == seg.index.saturating_add(1)
                        || (end.arc_pos - (seg.arc_start + t * seg.length)).abs() <= 2.5 * d)
                {
                    continue;
                }
                if best_seg.is_none_or(|(best_d, _)| d < best_d) {
                    best_seg = Some((d, proj));
                }
            }
            let chosen = match (best_end, best_seg) {
                (Some((ed, ep)), None) => Some((ed, ep)),
                (Some((ed, ep)), Some((sd, _))) if ed <= sd * 1.25 => Some((ed, ep)),
                (_, seg) => seg,
            };
            if let Some((_, target)) = chosen {
                let duplicate = bridges.iter().any(|&(ba, bb)| {
                    (ba.distance(end.point) <= DEFAULT_MERGE_TOL_MM
                        && bb.distance(target) <= DEFAULT_MERGE_TOL_MM)
                        || (ba.distance(target) <= DEFAULT_MERGE_TOL_MM
                            && bb.distance(end.point) <= DEFAULT_MERGE_TOL_MM)
                });
                if !duplicate {
                    bridges.push((end.point, target));
                }
            }
        }
        out.extend(bridges);
    }

    Ok(out)
}

fn project_point_to_segment(p: Point, a: Point, b: Point) -> (Point, f64, f64) {
    let ab = b - a;
    let len_sq = ab.hypot2();
    if len_sq <= 0.0 {
        return (a, p.distance(a), 0.0);
    }
    let t = ((p - a).dot(ab) / len_sq).clamp(0.0, 1.0);
    let proj = a + ab * t;
    (proj, p.distance(proj), t)
}

fn find_segment_splits(segments: &[(Point, Point)], tol: f64) -> Result<Vec<Vec<f64>>> {
    let n = segments.len();
    let mut splits: Vec<Vec<f64>> = vec![Vec::new(); n];
    let mut order: Vec<usize> = (0..n).collect();
    let boxes: Vec<[f64; 4]> = segments
        .iter()
        .map(|&(a, b)| {
            [
                a.x.min(b.x) - tol,
                a.y.min(b.y) - tol,
                a.x.max(b.x) + tol,
                a.y.max(b.y) + tol,
            ]
        })
        .collect();
    order.sort_by(|&i, &j| boxes[i][0].total_cmp(&boxes[j][0]));

    let mut total_splits = 0usize;
    for pos_i in 0..n {
        let i = order[pos_i];
        let bi = boxes[i];
        let (a, b) = segments[i];
        for &j in &order[pos_i + 1..] {
            let bj = boxes[j];
            if bj[0] > bi[2] {
                break;
            }
            if bj[3] < bi[1] || bj[1] > bi[3] {
                continue;
            }
            let (c, d) = segments[j];
            let mut local_i = Vec::new();
            let mut local_j = Vec::new();
            let count = record_segment_intersection(a, b, c, d, tol, &mut local_i, &mut local_j);
            splits[i].extend(local_i);
            splits[j].extend(local_j);
            total_splits = total_splits.saturating_add(count);
            if total_splits > MAX_REGION_INTERSECTIONS {
                return Err(GeomError(format!(
                    "too many intersections ({total_splits} > {MAX_REGION_INTERSECTIONS})"
                )));
            }
        }
    }
    Ok(splits)
}

fn record_segment_intersection(
    a: Point,
    b: Point,
    c: Point,
    d: Point,
    tol: f64,
    out_i: &mut Vec<f64>,
    out_j: &mut Vec<f64>,
) -> usize {
    let r = b - a;
    let s = d - c;
    let r_len = r.hypot();
    let s_len = s.hypot();
    if r_len <= tol || s_len <= tol {
        return 0;
    }
    let denom = r.cross(s);
    let mut added = 0usize;

    if denom.abs() > 1e-12 * r_len * s_len {
        let qp = c - a;
        let t = qp.cross(s) / denom;
        let u = qp.cross(r) / denom;
        let eps_t = tol / r_len;
        let eps_u = tol / s_len;
        if t >= -eps_t && t <= 1.0 + eps_t && u >= -eps_u && u <= 1.0 + eps_u {
            let tc = t.clamp(0.0, 1.0);
            let uc = u.clamp(0.0, 1.0);
            if tc > eps_t && tc < 1.0 - eps_t {
                out_i.push(tc);
                added += 1;
            }
            if uc > eps_u && uc < 1.0 - eps_u {
                out_j.push(uc);
                added += 1;
            }
        }
        return added;
    }

    // Parallel or collinear: project endpoints within perpendicular tolerance.
    let mut push_proj =
        |pt: Point, seg_a: Point, seg_b: Point, seg_len: f64, out: &mut Vec<f64>| {
            let dir = seg_b - seg_a;
            let len_sq = dir.hypot2();
            if len_sq <= 0.0 {
                return;
            }
            let t = (pt - seg_a).dot(dir) / len_sq;
            let eps = tol / seg_len;
            if t > eps && t < 1.0 - eps {
                let proj = seg_a + dir * t;
                if pt.distance(proj) <= tol {
                    out.push(t);
                    added += 1;
                }
            }
        };
    push_proj(c, a, b, r_len, out_i);
    push_proj(d, a, b, r_len, out_i);
    push_proj(a, c, d, s_len, out_j);
    push_proj(b, c, d, s_len, out_j);
    added
}

fn split_segments(segments: &[(Point, Point)], splits: &[Vec<f64>]) -> Vec<(Point, Point)> {
    let mut out = Vec::with_capacity(segments.len());
    for (&(a, b), ts_raw) in segments.iter().zip(splits) {
        if ts_raw.is_empty() {
            out.push((a, b));
            continue;
        }
        let len = a.distance(b);
        if len <= DEFAULT_MERGE_TOL_MM {
            continue;
        }
        let mut ts = ts_raw.clone();
        ts.sort_by(f64::total_cmp);
        let mut prev_t = 0.0;
        let mut prev_p = a;
        let eps = DEFAULT_MERGE_TOL_MM / len;
        for t in ts {
            let t = t.clamp(0.0, 1.0);
            if t - prev_t <= eps || 1.0 - t <= eps {
                continue;
            }
            let p = a.lerp(b, t);
            if prev_p.distance(p) > DEFAULT_MERGE_TOL_MM {
                out.push((prev_p, p));
                prev_p = p;
                prev_t = t;
            }
        }
        if prev_p.distance(b) > DEFAULT_MERGE_TOL_MM {
            out.push((prev_p, b));
        }
    }
    out
}

fn build_welded_graph(segments: &[(Point, Point)], tol: f64) -> (Vec<Point>, Vec<(usize, usize)>) {
    let cell = (tol * 2.0).max(1e-6);
    let mut grid: HashMap<(i64, i64), Vec<usize>> = HashMap::new();
    let mut vertices: Vec<Point> = Vec::new();
    let mut weld = |p: Point| -> usize {
        let cx = (p.x / cell).floor() as i64;
        let cy = (p.y / cell).floor() as i64;
        for dy in -1..=1 {
            for dx in -1..=1 {
                if let Some(bucket) = grid.get(&(cx + dx, cy + dy)) {
                    for &idx in bucket {
                        if let Some(&existing) = vertices.get(idx)
                            && existing.distance(p) <= tol
                        {
                            return idx;
                        }
                    }
                }
            }
        }
        let idx = vertices.len();
        vertices.push(p);
        grid.entry((cx, cy)).or_default().push(idx);
        idx
    };

    let mut edge_set: BTreeSet<(usize, usize)> = BTreeSet::new();
    for &(a, b) in segments {
        let u = weld(a);
        let v = weld(b);
        if u == v {
            continue;
        }
        edge_set.insert(if u < v { (u, v) } else { (v, u) });
    }
    (vertices, edge_set.into_iter().collect())
}

fn prune_degree_one_tails(vertex_count: usize, edges: &[(usize, usize)]) -> Vec<(usize, usize)> {
    let mut adj: Vec<Vec<usize>> = vec![Vec::new(); vertex_count];
    let mut degree = vec![0usize; vertex_count];
    let mut alive = vec![true; edges.len()];

    for (ei, &(u, v)) in edges.iter().enumerate() {
        adj[u].push(ei);
        adj[v].push(ei);
        degree[u] += 1;
        degree[v] += 1;
    }

    let mut queue: VecDeque<usize> = degree
        .iter()
        .enumerate()
        .filter_map(|(v, &d)| (d == 1).then_some(v))
        .collect();

    while let Some(v) = queue.pop_front() {
        if degree[v] != 1 {
            continue;
        }
        let Some(&ei) = adj[v].iter().find(|&&ei| alive[ei]) else {
            continue;
        };
        alive[ei] = false;
        let (u, w) = edges[ei];
        degree[u] = degree[u].saturating_sub(1);
        degree[w] = degree[w].saturating_sub(1);
        let other = if u == v { w } else { u };
        if degree[other] == 1 {
            queue.push_back(other);
        }
    }

    edges
        .iter()
        .enumerate()
        .filter_map(|(ei, &edge)| alive[ei].then_some(edge))
        .collect()
}

struct HalfEdge {
    from: usize,
    to: usize,
    twin: usize,
    angle: f64,
}

fn extract_minimal_faces(
    vertices: &[Point],
    edges: &[(usize, usize)],
) -> Result<Vec<(Vec<Point>, f64)>> {
    let mut half_edges: Vec<HalfEdge> = Vec::with_capacity(edges.len() * 2);
    let mut outgoing: Vec<Vec<usize>> = vec![Vec::new(); vertices.len()];

    for &(u, v) in edges {
        let a = vertices[u];
        let b = vertices[v];
        let ab = half_edges.len();
        let ba = ab + 1;
        half_edges.push(HalfEdge {
            from: u,
            to: v,
            twin: ba,
            angle: (b.y - a.y).atan2(b.x - a.x),
        });
        half_edges.push(HalfEdge {
            from: v,
            to: u,
            twin: ab,
            angle: (a.y - b.y).atan2(a.x - b.x),
        });
        outgoing[u].push(ab);
        outgoing[v].push(ba);
    }

    let mut pos_in_out = vec![0usize; half_edges.len()];
    for list in &mut outgoing {
        list.sort_by(|&i, &j| half_edges[i].angle.total_cmp(&half_edges[j].angle));
        for (pos, &he_idx) in list.iter().enumerate() {
            pos_in_out[he_idx] = pos;
        }
    }

    let mut visited = vec![false; half_edges.len()];
    let mut faces: Vec<(Vec<Point>, f64)> = Vec::new();
    let max_steps = half_edges.len().max(1);

    for start_he in 0..half_edges.len() {
        if visited[start_he] {
            continue;
        }
        let mut ring_verts: Vec<usize> = Vec::new();
        let mut cur = start_he;
        let mut closed = false;
        for _ in 0..=max_steps {
            if visited[cur] {
                closed = cur == start_he;
                break;
            }
            visited[cur] = true;
            ring_verts.push(half_edges[cur].from);
            let target = half_edges[cur].to;
            let twin = half_edges[cur].twin;
            let list = &outgoing[target];
            if list.is_empty() {
                break;
            }
            let twin_pos = pos_in_out[twin];
            let next_pos = (twin_pos + list.len() - 1) % list.len();
            cur = list[next_pos];
            if cur == start_he {
                closed = true;
                break;
            }
        }
        if !closed {
            continue;
        }

        let cleaned = strip_spikes(&ring_verts);
        if cleaned.len() < 3 {
            continue;
        }
        let pts: Vec<Point> = cleaned.into_iter().map(|idx| vertices[idx]).collect();
        let area = signed_area(&pts);
        if area.is_finite() && area > 1e-9 {
            faces.push((pts, area));
            if faces.len() > MAX_EXTRACTED_REGIONS {
                return Err(GeomError(format!(
                    "too many enclosed regions ({} > {MAX_EXTRACTED_REGIONS})",
                    faces.len()
                )));
            }
        }
    }
    Ok(faces)
}

fn strip_spikes(ring: &[usize]) -> Vec<usize> {
    let mut out: Vec<usize> = Vec::with_capacity(ring.len());
    for &v in ring {
        if out.len() >= 2 && out[out.len() - 2] == v {
            out.pop();
        } else {
            out.push(v);
        }
    }
    while out.len() >= 3 && out.first() == out.last() {
        out.pop();
    }
    out
}

fn build_region_hierarchy(
    faces: Vec<(Vec<Point>, f64)>,
    min_area_mm2: f64,
) -> Vec<ExtractedRegion> {
    let bounds: Vec<Rect> = faces
        .iter()
        .map(|(pts, _)| crate::bounds_of_points(pts).unwrap_or(Rect::ZERO))
        .collect();
    let interiors: Vec<Point> = faces
        .iter()
        .map(|(pts, _)| interior_point_of_polygon(pts))
        .collect();

    let mut parent: Vec<Option<usize>> = vec![None; faces.len()];
    for i in 0..faces.len() {
        let probe = interiors[i];
        let area_i = faces[i].1;
        let mut best: Option<(usize, f64)> = None;
        for j in 0..faces.len() {
            if i == j {
                continue;
            }
            let area_j = faces[j].1;
            if area_j <= area_i {
                continue;
            }
            let bj = bounds[j];
            if probe.x < bj.x0 || probe.x > bj.x1 || probe.y < bj.y0 || probe.y > bj.y1 {
                continue;
            }
            if point_in_polygon(probe, &faces[j].0)
                && best.is_none_or(|(_, best_area)| area_j < best_area)
            {
                best = Some((j, area_j));
            }
        }
        parent[i] = best.map(|(j, _)| j);
    }

    let mut holes_by_parent: Vec<Vec<Vec<Point>>> = vec![Vec::new(); faces.len()];
    let mut hole_area_by_parent = vec![0.0f64; faces.len()];
    for (child_idx, maybe_parent) in parent.iter().enumerate() {
        if let Some(p) = *maybe_parent {
            let mut hole = faces[child_idx].0.clone();
            hole.reverse();
            holes_by_parent[p].push(hole);
            hole_area_by_parent[p] += faces[child_idx].1;
        }
    }

    faces
        .into_iter()
        .zip(holes_by_parent)
        .zip(hole_area_by_parent)
        .filter_map(|(((outer, area), holes), hole_area)| {
            let net_area = area - hole_area;
            (net_area.is_finite() && net_area > min_area_mm2).then_some(ExtractedRegion {
                outer,
                holes,
                area_mm2: net_area,
            })
        })
        .collect()
}

/// Even-odd ray-cast containment test for a closed polygon ring.
fn point_in_polygon(point: Point, ring: &[Point]) -> bool {
    if ring.len() < 3 {
        return false;
    }
    let mut inside = false;
    let mut j = ring.len() - 1;
    for i in 0..ring.len() {
        let a = ring[i];
        let b = ring[j];
        let crosses_y = (a.y > point.y) != (b.y > point.y);
        if crosses_y {
            let x_cross = (b.x - a.x) * (point.y - a.y) / (b.y - a.y) + a.x;
            if point.x < x_cross {
                inside = !inside;
            }
        }
        j = i;
    }
    inside
}

/// Compute a point strictly inside `ring` by probing a horizontal scanline at the midpoint
/// of the widest gap between consecutive distinct vertex Y coordinates.
fn interior_point_of_polygon(ring: &[Point]) -> Point {
    let mut ys: Vec<f64> = ring.iter().map(|p| p.y).collect();
    ys.sort_by(f64::total_cmp);
    ys.dedup_by(|a, b| (*a - *b).abs() <= DEFAULT_MERGE_TOL_MM);

    let mut best_y: Option<(f64, f64)> = None;
    for pair in ys.windows(2) {
        let gap = pair[1] - pair[0];
        if best_y.is_none_or(|(best_gap, _)| gap > best_gap) {
            best_y = Some((gap, (pair[0] + pair[1]) * 0.5));
        }
    }
    if let Some((_, y)) = best_y {
        let mut xs: Vec<f64> = Vec::new();
        for i in 0..ring.len() {
            let a = ring[i];
            let b = ring[(i + 1) % ring.len()];
            if (a.y > y) != (b.y > y) {
                let x = (b.x - a.x) * (y - a.y) / (b.y - a.y) + a.x;
                if x.is_finite() {
                    xs.push(x);
                }
            }
        }
        xs.sort_by(f64::total_cmp);
        if xs.len() >= 2 {
            return Point::new((xs[0] + xs[1]) * 0.5, y);
        }
    }
    let count = ring.len().max(1) as f64;
    let sum = ring
        .iter()
        .fold(kurbo::Vec2::ZERO, |acc, p| acc + p.to_vec2());
    (sum / count).to_point()
}

#[cfg(test)]
mod tests {
    use super::*;
    use kurbo::Affine;

    fn rect_path(x: f64, y: f64, w: f64, h: f64) -> BezPath {
        let mut p = BezPath::new();
        p.move_to((x, y));
        p.line_to((x + w, y));
        p.line_to((x + w, y + h));
        p.line_to((x, y + h));
        p.close_path();
        p
    }

    #[test]
    fn figure_eight_open_path_extracts_two_atomic_regions() {
        // Open bow-tie / figure-8 crossing at (10, 10).
        let mut path = BezPath::new();
        path.move_to((0.0, 0.0));
        path.line_to((20.0, 20.0));
        path.line_to((20.0, 0.0));
        path.line_to((0.0, 20.0));
        path.line_to((0.0, 0.0));
        let regions = extract_enclosed_regions(&[&path], RegionOptions::default()).unwrap();
        assert_eq!(regions.len(), 2);
        assert!(regions.iter().all(|r| r.holes.is_empty()));
        assert!(regions.iter().all(|r| (r.area_mm2 - 100.0).abs() < 1e-3));

        let left = region_at_point(&[&path], Point::new(3.0, 10.0), RegionOptions::default())
            .unwrap()
            .unwrap();
        let right = region_at_point(&[&path], Point::new(17.0, 10.0), RegionOptions::default())
            .unwrap()
            .unwrap();
        assert_ne!(left.outer, right.outer);
    }

    #[test]
    fn square_split_by_cross_lines_extracts_four_cells() {
        let outer = rect_path(0.0, 0.0, 20.0, 20.0);
        let mut cross = BezPath::new();
        cross.move_to((10.0, -5.0));
        cross.line_to((10.0, 25.0));
        cross.move_to((-5.0, 10.0));
        cross.line_to((25.0, 10.0));
        let regions =
            extract_enclosed_regions(&[&outer, &cross], RegionOptions::default()).unwrap();
        assert_eq!(regions.len(), 4);
        assert!(regions.iter().all(|r| (r.area_mm2 - 100.0).abs() < 1e-3));
    }

    #[test]
    fn concentric_squares_produce_ring_with_hole_and_inner_region() {
        let outer = rect_path(0.0, 0.0, 20.0, 20.0);
        let inner = rect_path(5.0, 5.0, 10.0, 10.0);
        let regions =
            extract_enclosed_regions(&[&outer, &inner], RegionOptions::default()).unwrap();
        assert_eq!(regions.len(), 2);

        let ring = region_at_point(
            &[&outer, &inner],
            Point::new(2.0, 2.0),
            RegionOptions::default(),
        )
        .unwrap()
        .unwrap();
        assert_eq!(ring.holes.len(), 1);
        assert!((ring.area_mm2 - 300.0).abs() < 1e-3);

        let center = region_at_point(
            &[&outer, &inner],
            Point::new(10.0, 10.0),
            RegionOptions::default(),
        )
        .unwrap()
        .unwrap();
        assert!(center.holes.is_empty());
        assert!((center.area_mm2 - 100.0).abs() < 1e-3);
    }

    #[test]
    fn loop_with_dangling_tails_prunes_tails() {
        let mut path = BezPath::new();
        path.move_to((-10.0, 0.0));
        path.line_to((10.0, 0.0));
        path.line_to((10.0, 10.0));
        path.line_to((0.0, 10.0));
        path.line_to((0.0, -10.0));
        let regions = extract_enclosed_regions(&[&path], RegionOptions::default()).unwrap();
        assert_eq!(regions.len(), 1);
        assert!((regions[0].area_mm2 - 100.0).abs() < 1e-3);
    }

    #[test]
    fn intersecting_cubic_beziers_extract_lens_region() {
        let mut c1 = BezPath::new();
        c1.move_to((0.0, 0.0));
        c1.curve_to((10.0, 15.0), (20.0, 15.0), (30.0, 0.0));
        let mut c2 = BezPath::new();
        c2.move_to((0.0, 0.0));
        c2.curve_to((10.0, -15.0), (20.0, -15.0), (30.0, 0.0));
        let regions = extract_enclosed_regions(&[&c1, &c2], RegionOptions::default()).unwrap();
        assert_eq!(regions.len(), 1);
        assert!(regions[0].area_mm2 > 200.0);
        assert!(regions[0].contains_point(Point::new(15.0, 0.0)));
    }

    #[test]
    fn open_stroke_without_loop_returns_empty() {
        let mut path = BezPath::new();
        path.move_to((0.0, 0.0));
        path.line_to((10.0, 5.0));
        path.line_to((20.0, 0.0));
        let regions = extract_enclosed_regions(&[&path], RegionOptions::default()).unwrap();
        assert!(regions.is_empty());
    }

    #[test]
    fn gap_closing_bridges_near_closed_loop() {
        let mut path = BezPath::new();
        path.move_to((0.0, 0.0));
        path.line_to((10.0, 0.0));
        path.line_to((10.0, 10.0));
        path.line_to((0.0, 10.0));
        path.line_to((0.0, 0.6));

        assert!(
            extract_enclosed_regions(&[&path], RegionOptions::default())
                .unwrap()
                .is_empty()
        );
        let opts = RegionOptions {
            close_gap_mm: 1.0,
            ..RegionOptions::default()
        };
        let regions = extract_enclosed_regions(&[&path], opts).unwrap();
        assert_eq!(regions.len(), 1);
        assert!((regions[0].area_mm2 - 100.0).abs() < 1e-3);
    }

    #[test]
    fn gap_closing_bridges_multi_segment_curved_open_loop() {
        let radius = 20.0;
        let gap_angle = 1.8 / radius;
        let segments = 40;
        let mut path = BezPath::new();
        for i in 0..=segments {
            let angle = (std::f64::consts::TAU - gap_angle) * (i as f64) / (segments as f64);
            let pt = Point::new(radius * angle.cos(), radius * angle.sin());
            if i == 0 {
                path.move_to(pt);
            } else {
                path.line_to(pt);
            }
        }
        assert!(
            extract_enclosed_regions(&[&path], RegionOptions::default())
                .unwrap()
                .is_empty()
        );
        let opts = RegionOptions {
            close_gap_mm: 2.0,
            ..RegionOptions::default()
        };
        let regions = extract_enclosed_regions(&[&path], opts).unwrap();
        assert_eq!(regions.len(), 1);
        let expected_area = std::f64::consts::PI * radius * radius;
        assert!(
            (regions[0].area_mm2 - expected_area).abs() < 40.0,
            "got area {}",
            regions[0].area_mm2
        );
    }

    #[test]
    fn gap_closing_bridges_t_junction_gap() {
        let outer = rect_path(0.0, 0.0, 20.0, 20.0);
        let mut divider = BezPath::new();
        divider.move_to((10.0, 0.0));
        divider.line_to((10.0, 18.5));
        assert_eq!(
            extract_enclosed_regions(&[&outer, &divider], RegionOptions::default())
                .unwrap()
                .len(),
            1
        );
        let opts = RegionOptions {
            close_gap_mm: 2.0,
            ..RegionOptions::default()
        };
        let regions = extract_enclosed_regions(&[&outer, &divider], opts).unwrap();
        assert_eq!(regions.len(), 2);
        assert!(regions.iter().all(|r| (r.area_mm2 - 200.0).abs() < 1e-3));
    }

    #[test]
    fn gap_closing_skips_endpoints_already_touching_a_boundary() {
        let outer = rect_path(0.0, 0.0, 20.0, 20.0);
        let mut full_divider = BezPath::new();
        full_divider.move_to((10.0, 0.0));
        full_divider.line_to((10.0, 20.0));
        let mut short_divider = BezPath::new();
        short_divider.move_to((11.0, 1.0));
        short_divider.line_to((11.0, 19.0));
        let opts = RegionOptions {
            close_gap_mm: 2.0,
            ..RegionOptions::default()
        };
        let regions =
            extract_enclosed_regions(&[&outer, &full_divider, &short_divider], opts).unwrap();
        assert_eq!(regions.len(), 3);
    }

    #[test]
    fn min_area_threshold_preserves_smaller_holes_when_filtering_net_regions() {
        let outer = rect_path(0.0, 0.0, 20.0, 20.0);
        let inner = rect_path(5.0, 5.0, 10.0, 10.0);
        let opts = RegionOptions {
            min_area_mm2: 150.0,
            ..RegionOptions::default()
        };
        let regions = extract_enclosed_regions(&[&outer, &inner], opts).unwrap();
        assert_eq!(regions.len(), 1);
        assert_eq!(regions[0].holes.len(), 1);
        assert!((regions[0].area_mm2 - 300.0).abs() < 1e-3);
    }

    #[test]
    fn gap_closing_bridges_half_arc_across_wide_chord() {
        let radius = 30.0;
        let segments = 24;
        let mut arc = BezPath::new();
        for i in 0..=segments {
            let angle = std::f64::consts::PI * (i as f64) / (segments as f64);
            let pt = Point::new(radius * angle.cos(), radius * angle.sin());
            if i == 0 {
                arc.move_to(pt);
            } else {
                arc.line_to(pt);
            }
        }
        assert!(
            extract_enclosed_regions(&[&arc], RegionOptions::default())
                .unwrap()
                .is_empty()
        );
        let opts = RegionOptions {
            close_gap_mm: 65.0,
            ..RegionOptions::default()
        };
        let regions = extract_enclosed_regions(&[&arc], opts).unwrap();
        assert_eq!(regions.len(), 1);
        let expected_area = 0.5 * std::f64::consts::PI * radius * radius;
        assert!(
            (regions[0].area_mm2 - expected_area).abs() < 40.0,
            "got area {}",
            regions[0].area_mm2
        );

        // A subdivided straight line has zero enclosed area even when its ends are bridged.
        let mut line = BezPath::new();
        line.move_to((0.0, 0.0));
        line.line_to((20.0, 0.0));
        line.line_to((40.0, 0.0));
        let line_opts = RegionOptions {
            close_gap_mm: 50.0,
            ..RegionOptions::default()
        };
        assert!(
            extract_enclosed_regions(&[&line], line_opts)
                .unwrap()
                .is_empty()
        );
    }

    #[test]
    fn non_finite_and_segment_cap_are_rejected() {
        let mut bad = BezPath::new();
        bad.move_to((f64::NAN, 0.0));
        bad.line_to((10.0, 0.0));
        assert!(extract_enclosed_regions(&[&bad], RegionOptions::default()).is_err());

        let square = rect_path(0.0, 0.0, 1.0, 1.0);
        let copies: Vec<BezPath> = (0..2_100)
            .map(|i| {
                let mut p = square.clone();
                p.apply_affine(Affine::translate((i as f64 * 2.0, 0.0)));
                p
            })
            .collect();
        let refs: Vec<&BezPath> = copies.iter().collect();
        assert!(extract_enclosed_regions(&refs, RegionOptions::default()).is_err());
    }
}
