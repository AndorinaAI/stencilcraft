//! Kerf compensation: offset every closed cut contour so the cut part lands at its
//! drawn size. A laser or blade removes a strip `kerf` wide; the centreline that
//! would sit on the drawn outline must therefore move outward by `kerf / 2` on
//! outer contours and inward by `kerf / 2` on counters.
//!
//! Every contour moves through VectorCraft's path offsetter (see `docs/gaps.md` 2), to within
//! its 1 µm stroking tolerance: a shrink closes up a feature thinner than twice the distance
//! (and splits a pinched neck) instead of turning it inside out, and a grow merges a concavity
//! narrower than twice the distance. Corners are joined miter (bevelled past the corner
//! limit), round or bevel ([`JoinStyle`]); [`offset_path`] takes a signed distance, so a
//! negative one is an internal offset. Kerf compensation still cuts a hole narrower than the
//! kerf on its drawn line. Counters are detected by point containment against the shape's
//! other contours, not full winding algebra yet.

use kurbo::Point;
use serde::{Deserialize, Serialize};
use stencilcraft_doc::{Document, OperationKind};
use stencilcraft_geom::{Polyline, signed_area};

#[derive(Debug, thiserror::Error)]
pub enum KerfError {
    #[error("kerf: {0}")]
    Invalid(String),
    #[error("kerf: {0}")]
    Model(String),
}

/// How the offset outline turns a corner that opens a gap (a convex corner when
/// growing, a reflex one when shrinking). Corners that close up always meet at the
/// intersection of the two offset edges, whatever the style.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum JoinStyle {
    /// Extend both edges until they meet, clamped by the miter (corner) limit.
    #[default]
    Miter,
    /// Sweep an arc of radius `|delta|` around the original corner.
    Round,
    /// Cut the corner straight across between the two offset edges.
    Bevel,
}

impl JoinStyle {
    /// Parses `miter`, `round` or `bevel`.
    pub fn parse(name: &str) -> Option<Self> {
        match name.trim() {
            "miter" => Some(Self::Miter),
            "round" => Some(Self::Round),
            "bevel" => Some(Self::Bevel),
            _ => None,
        }
    }
}

/// The miter limit every caller used before it became a parameter.
pub const DEFAULT_MITER_LIMIT: f64 = 4.0;

/// Corner handling for an offset.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct OffsetOptions {
    pub join: JoinStyle,
    /// Longest miter allowed, as a multiple of the offset distance (the "corner
    /// limit"); a sharper corner is bevelled. Must be finite and at least 1.
    pub miter_limit: f64,
}

impl Default for OffsetOptions {
    fn default() -> Self {
        Self {
            join: JoinStyle::Miter,
            miter_limit: DEFAULT_MITER_LIMIT,
        }
    }
}

impl OffsetOptions {
    fn validate(&self) -> Result<(), KerfError> {
        if !(self.miter_limit.is_finite() && self.miter_limit >= 1.0) {
            return Err(KerfError::Invalid(format!(
                "corner limit {} is not a finite number of at least 1",
                self.miter_limit
            )));
        }
        Ok(())
    }
}

/// Apply kerf compensation to a document: every closed cut contour moves by
/// `kerf / 2` — outward on outer contours, inward when all of a contour's vertices
/// lie inside another contour of the same shape (a counter, e.g. material that
/// must fall out). Engrave shapes and open contours are left unchanged: tool
/// compensation for them is a machine-side setting. Returns a new document; the
/// input document is never mutated.
pub fn apply(doc: &Document, miter_limit: f64) -> Result<Document, KerfError> {
    apply_with(
        doc,
        &OffsetOptions {
            join: JoinStyle::Miter,
            miter_limit: miter_limit.abs().max(1.0),
        },
    )
}

/// Whether `doc` has any kerf compensation to apply during export: either the document-wide
/// kerf is enabled (`apply_to_exports && width_mm > 0`) or a visible Cut operation carries a
/// positive per-operation `kerf_mm`.
pub fn has_export_kerf(doc: &Document) -> bool {
    if doc.kerf.apply_to_exports && doc.kerf.width_mm > 0.0 {
        return true;
    }
    doc.operations
        .iter()
        .any(|op| op.visible && op.kind == OperationKind::Cut && op.settings.kerf_mm > 0.0)
}

/// Apply kerf compensation for export when enabled on the document or on a visible Cut operation.
/// Returns `doc` borrowed untouched when no kerf compensation is active so Bezier curves stay exact.
pub fn apply_for_export<'a>(
    doc: &'a Document,
    options: &OffsetOptions,
) -> Result<std::borrow::Cow<'a, Document>, KerfError> {
    if !has_export_kerf(doc) {
        return Ok(std::borrow::Cow::Borrowed(doc));
    }
    if doc.kerf.apply_to_exports {
        apply_with(doc, options).map(std::borrow::Cow::Owned)
    } else {
        let mut scoped = doc.clone();
        scoped.kerf.width_mm = 0.0;
        apply_with(&scoped, options).map(std::borrow::Cow::Owned)
    }
}

/// [`apply`] with a choice of corner join and corner limit.
pub fn apply_with(doc: &Document, options: &OffsetOptions) -> Result<Document, KerfError> {
    options.validate()?;
    if !doc.kerf.width_mm.is_finite() || doc.kerf.width_mm < 0.0 {
        return Err(KerfError::Invalid(format!(
            "kerf width {} mm is not a valid non-negative width",
            doc.kerf.width_mm
        )));
    }
    let mut out = doc.clone();
    let mut compensated = std::collections::HashSet::new();
    for oi in 0..out.operations.len() {
        if out.operations[oi].kind != OperationKind::Cut {
            continue;
        }
        let op_kerf = out.operations[oi].settings.kerf_mm;
        if !op_kerf.is_finite() || op_kerf < 0.0 {
            return Err(KerfError::Invalid(format!(
                "operation kerf width {op_kerf} mm is not a valid non-negative width"
            )));
        }
        let effective_width = if op_kerf > 0.0 {
            op_kerf
        } else {
            doc.kerf.width_mm
        };
        if effective_width <= 0.0 {
            continue;
        }
        let delta = effective_width / 2.0;
        let members = out.operations[oi].members.clone();
        for id in members {
            if !compensated.insert(id) {
                continue;
            }
            if let Some(shape) = out.get_shape_mut(id) {
                shape.path = offset_shape_path(&shape.path, delta, options, Collapsed::KeepDrawn)?;
            }
        }
    }
    Ok(out)
}

/// Offset one shape's outline by `distance` mm: positive grows the solid (outer
/// contours move out, holes shrink), negative is an internal offset (outer contours
/// move in, holes grow). Open subpaths pass through unchanged; the result is a
/// flattened polyline path.
pub fn offset_path(
    path: &kurbo::BezPath,
    distance: f64,
    options: &OffsetOptions,
) -> Result<kurbo::BezPath, KerfError> {
    options.validate()?;
    if !distance.is_finite() {
        return Err(KerfError::Invalid(format!(
            "offset distance {distance} mm is not finite"
        )));
    }
    offset_shape_path(path, distance, options, Collapsed::Remove)
}

/// What becomes of a contour that closes up entirely when it shrinks.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Collapsed {
    /// An internal offset: the feature is gone.
    Remove,
    /// Kerf compensation: a hole narrower than the kerf is still cut, on its drawn line
    /// (the beam makes it a little larger than drawn), rather than lost.
    KeepDrawn,
}

/// Offsets every closed subpath of one path by `delta`, deciding the side via
/// containment against the shape's other subpaths.
fn offset_shape_path(
    path: &kurbo::BezPath,
    delta: f64,
    options: &OffsetOptions,
    collapsed: Collapsed,
) -> Result<kurbo::BezPath, KerfError> {
    // A closed contour drawn back to its start before closing (as rectangles are) repeats
    // its first point; that zero-length edge would put an offset vertex on the original
    // corner, so repeated points are dropped first.
    // One subpath per polyline: `Polyline::from_path` starts a new one at every move.
    let mut subpaths: Vec<kurbo::BezPath> = Vec::new();
    for el in path.elements() {
        match el {
            kurbo::PathEl::MoveTo(_) => subpaths.push(kurbo::BezPath::from_vec(vec![*el])),
            _ => {
                if let Some(last) = subpaths.last_mut() {
                    last.push(*el);
                }
            }
        }
    }
    let lines: Vec<Polyline> = Polyline::from_path(path)
        .into_iter()
        .map(|mut pl| {
            pl.points.dedup_by(|a, b| a.distance(*b) <= 1e-9);
            if pl.closed {
                while pl.points.len() > 1
                    && pl
                        .points
                        .first()
                        .zip(pl.points.last())
                        .is_some_and(|(a, b)| a.distance(*b) <= 1e-9)
                {
                    pl.points.pop();
                }
            }
            pl
        })
        .collect();
    let mut moved: Vec<Polyline> = Vec::with_capacity(lines.len());
    let mut closed_up = false;
    for (i, pl) in lines.iter().enumerate() {
        if !pl.closed || pl.points.len() < 3 {
            moved.push(pl.clone());
            continue;
        }
        // Nesting depth decides the side: a contour inside an odd number of other
        // contours is a hole (material falls out, offset inward), at an even depth it
        // is solid again (offset outward). Counting only "inside something" would
        // push an island inside a hole the wrong way.
        let depth = lines
            .iter()
            .enumerate()
            .filter(|(j, other)| {
                *j != i && other.closed && other.points.len() >= 3 && is_inside(pl, other)
            })
            .count();
        let signed = if depth % 2 == 1 { -delta } else { delta };
        // VectorCraft's offsetter resolves what a move closes up: a shrink removes a
        // feature thinner than twice the distance and splits a pinched neck, a grow merges
        // a concavity narrower than twice the distance.
        // The source curves, not their flattening: fewer, exact segments for the offsetter.
        let pieces = match subpaths.get(i) {
            Some(ring) if signed.abs() >= 1e-12 => offset_ring(ring, signed, options),
            _ => offset_contour(&pl.points, signed, options),
        };
        if pieces.is_empty() && collapsed == Collapsed::KeepDrawn {
            moved.push(pl.clone());
        } else {
            closed_up |= pieces.is_empty();
            moved.extend(pieces);
        }
    }
    // Rebuild as a polyline path: cut machines follow straight steps anyway, so
    // the flattened outline is the honest representation post-compensation.
    let mut out = kurbo::BezPath::new();
    for pl in &moved {
        let Some(first) = pl.points.first() else {
            continue;
        };
        out.move_to(*first);
        for p in pl.points.iter().skip(1) {
            out.line_to(*p);
        }
        if pl.closed {
            out.close_path();
        }
    }
    if out.elements().is_empty() && !path.elements().is_empty() {
        return Err(KerfError::Model(if closed_up {
            format!(
                "nothing is left: the shape is thinner than twice the {} mm offset",
                delta.abs()
            )
        } else {
            "the path has no plottable contours".to_string()
        }));
    }
    Ok(out)
}

/// The closed contour `points` taken as a solid and moved by `delta` (positive grows,
/// whichever way it winds): every piece left, none when it closes up entirely.
fn offset_contour(points: &[Point], delta: f64, options: &OffsetOptions) -> Vec<Polyline> {
    if delta.abs() < 1e-12 {
        // A zero kerf leaves the contour as drawn (the offsetter would rotate its start).
        return vec![Polyline {
            points: points.to_vec(),
            closed: true,
        }];
    }
    let mut ring = kurbo::BezPath::new();
    for (n, p) in points.iter().enumerate() {
        if n == 0 {
            ring.move_to(*p);
        } else {
            ring.line_to(*p);
        }
    }
    ring.close_path();
    offset_ring(&ring, delta, options)
}

/// One closed subpath taken as a solid and moved by `delta` (non-zero), as polylines.
fn offset_ring(ring: &kurbo::BezPath, delta: f64, options: &OffsetOptions) -> Vec<Polyline> {
    let join = match options.join {
        JoinStyle::Miter => vectorcraft_pathops::Join::Miter,
        JoinStyle::Round => vectorcraft_pathops::Join::Round,
        JoinStyle::Bevel => vectorcraft_pathops::Join::Bevel,
    };
    let path = vectorcraft_geom::PathData::from_bezpath(ring);
    let out =
        vectorcraft_pathops::offset_path(&path, delta, join, options.miter_limit).to_bezpath();
    Polyline::from_path(&out)
        .into_iter()
        .map(|mut pl| {
            // Like the input: no repeated points, no closing point equal to the start.
            pl.points.dedup_by(|a, b| a.distance(*b) <= 1e-9);
            while pl.points.len() > 1
                && pl
                    .points
                    .first()
                    .zip(pl.points.last())
                    .is_some_and(|(a, b)| a.distance(*b) <= 1e-9)
            {
                pl.points.pop();
            }
            pl
        })
        .filter(|pl| pl.closed && pl.points.len() >= 3 && signed_area(&pl.points).abs() > 1e-12)
        .collect()
}

/// Are all the vertices of `pl` inside `ring` (a closed contour)?
fn is_inside(pl: &Polyline, ring: &Polyline) -> bool {
    ring.closed && pl.points.iter().all(|p| in_ring(p, &ring.points))
}

/// Point-in-polygon (even-odd ray cast). Vertices and boundary points count as
/// inside; rings with fewer than 3 points report outside.
fn in_ring(p: &Point, ring: &[Point]) -> bool {
    if ring.len() < 3 {
        return false;
    }
    let mut inside = false;
    let n = ring.len();
    for i in 0..n {
        let a = ring[i];
        let b = ring[(i + 1) % n];
        if (a.y > p.y) != (b.y > p.y) {
            let x_at = a.x + (p.y - a.y) / (b.y - a.y) * (b.x - a.x);
            if p.x < x_at {
                inside = !inside;
            }
        }
    }
    inside
}

#[cfg(test)]
mod closing_segment_tests {
    use super::*;

    /// Regression: a contour drawn back to its start before closing (as the engine's
    /// rectangles are) left a vertex of the offset on the original corner.
    #[test]
    fn a_repeated_start_point_does_not_pin_the_offset_to_the_corner() {
        let mut p = kurbo::BezPath::new();
        p.move_to((0.0, 0.0));
        p.line_to((10.0, 0.0));
        p.line_to((10.0, 10.0));
        p.line_to((0.0, 10.0));
        p.line_to((0.0, 0.0));
        p.close_path();
        let options = OffsetOptions {
            join: JoinStyle::Round,
            miter_limit: 4.0,
        };
        let out = offset_path(&p, 2.0, &options).expect("offset");
        let mut inside = Vec::new();
        kurbo::flatten(out.iter(), 0.01, |el| {
            if let kurbo::PathEl::LineTo(q) | kurbo::PathEl::MoveTo(q) = el
                && q.x > -1.0
                && q.x < 11.0
                && q.y > -1.0
                && q.y < 11.0
            {
                inside.push(q);
            }
        });
        assert!(
            inside.is_empty(),
            "points left inside the offset: {inside:?}"
        );
    }
}

#[cfg(test)]
mod tests {

    fn closed(points: &[(f64, f64)]) -> kurbo::BezPath {
        let mut p = kurbo::BezPath::new();
        for (n, &(x, y)) in points.iter().enumerate() {
            if n == 0 {
                p.move_to((x, y));
            } else {
                p.line_to((x, y));
            }
        }
        p.close_path();
        p
    }

    fn contour_areas(path: &kurbo::BezPath) -> Vec<f64> {
        Polyline::from_path(path)
            .into_iter()
            .filter(|pl| pl.closed)
            .map(|pl| signed_area(&pl.points).abs())
            .collect()
    }

    #[test]
    fn a_thin_feature_vanishes_instead_of_inverting() {
        // A 10 × 1 strip shrunk by 0.8 has nothing left.
        let strip = closed(&[(0.0, 0.0), (10.0, 0.0), (10.0, 1.0), (0.0, 1.0)]);
        let out = offset_path(&strip, -0.8, &OffsetOptions::default()).unwrap_or_default();
        let areas = contour_areas(&out);
        assert!(
            areas.iter().all(|a| *a < 1e-6),
            "inverted leftovers: {areas:?}"
        );
        // Wound the other way, the same.
        let clockwise = closed(&[(0.0, 0.0), (0.0, 1.0), (10.0, 1.0), (10.0, 0.0)]);
        let out = offset_path(&clockwise, -0.8, &OffsetOptions::default()).unwrap_or_default();
        assert!(contour_areas(&out).iter().all(|a| *a < 1e-6));
        let shrunk = offset_path(&clockwise, -0.25, &OffsetOptions::default()).unwrap();
        let areas = contour_areas(&shrunk);
        assert!(
            areas.len() == 1 && (areas[0] - 9.5 * 0.5).abs() < 1e-6,
            "{areas:?}"
        );
    }

    #[test]
    fn a_pinched_shape_splits_where_its_neck_closes() {
        // Two 10 × 10 squares joined by a 1 mm neck; shrinking by 1 closes the neck and
        // leaves two 8 × 8 squares.
        let dumbbell = closed(&[
            (0.0, 0.0),
            (10.0, 0.0),
            (10.0, 4.5),
            (20.0, 4.5),
            (20.0, 0.0),
            (30.0, 0.0),
            (30.0, 10.0),
            (20.0, 10.0),
            (20.0, 5.5),
            (10.0, 5.5),
            (10.0, 10.0),
            (0.0, 10.0),
        ]);
        let out = offset_path(&dumbbell, -1.0, &OffsetOptions::default()).unwrap();
        let mut areas = contour_areas(&out);
        areas.retain(|a| *a > 1e-6);
        assert_eq!(areas.len(), 2, "{areas:?}");
        assert!(areas.iter().all(|a| (a - 64.0).abs() < 0.5), "{areas:?}");
    }

    #[test]
    fn an_offset_that_closes_everything_says_why() {
        let strip = closed(&[(0.0, 0.0), (10.0, 0.0), (10.0, 1.0), (0.0, 1.0)]);
        let err = offset_path(&strip, -0.8, &OffsetOptions::default()).unwrap_err();
        assert!(
            err.to_string()
                .contains("thinner than twice the 0.8 mm offset"),
            "{err}"
        );
        assert!(!err.to_string().contains("kerf: kerf:"), "{err}");
    }

    #[test]
    fn kerf_compensation_keeps_a_hole_narrower_than_the_kerf() {
        // A 20 × 20 plate with a 0.3 mm slot; a 0.5 mm kerf would close the slot.
        let mut plate = closed(&[(0.0, 0.0), (20.0, 0.0), (20.0, 20.0), (0.0, 20.0)]);
        let slot = closed(&[(5.0, 10.0), (5.0, 10.3), (15.0, 10.3), (15.0, 10.0)]);
        plate.extend(slot.elements().iter().copied());
        let out = offset_shape_path(
            &plate,
            0.25,
            &OffsetOptions::default(),
            Collapsed::KeepDrawn,
        )
        .unwrap();
        let areas = contour_areas(&out);
        assert_eq!(areas.len(), 2, "the slot is still cut: {areas:?}");
        assert!(
            areas.iter().any(|a| (a - 3.0).abs() < 1e-6),
            "on its drawn line: {areas:?}"
        );
        // As an internal design offset the same slot closes.
        let gone =
            offset_shape_path(&plate, 0.25, &OffsetOptions::default(), Collapsed::Remove).unwrap();
        assert_eq!(contour_areas(&gone).len(), 1);
    }

    #[test]
    fn a_plain_inward_offset_is_unchanged() {
        let square = closed(&[(0.0, 0.0), (10.0, 0.0), (10.0, 10.0), (0.0, 10.0)]);
        let out = offset_path(&square, -1.0, &OffsetOptions::default()).unwrap();
        let areas = contour_areas(&out);
        assert_eq!(areas.len(), 1);
        assert!((areas[0] - 64.0).abs() < 1e-6, "{areas:?}");
    }

    use super::*;
    use stencilcraft_doc::{Board, KerfSettings, Layer, Operation, OperationSettings};
    use stencilcraft_geom::bounds_of_points;

    /// A cut layer.
    fn cut_layer() -> Layer {
        Layer::new("cut")
    }

    /// The document's only operation pass: a Cut over every base-layer member.
    fn cut_op(doc: &Document) -> Operation {
        Operation {
            id: 1,
            name: "cut".to_string(),
            kind: OperationKind::Cut,
            settings: OperationSettings::default(),
            color: None,
            visible: true,
            locked: false,
            members: doc.layers[0].members.clone(),
            icon: None,
        }
    }

    /// The `i`-th member shape of `layer` in `doc`.
    fn member(doc: &Document, layer: usize, i: usize) -> &stencilcraft_doc::Shape {
        doc.get_shape(doc.layers[layer].members[i]).unwrap()
    }

    /// Mutable variant of [`member`].
    fn member_mut(doc: &mut Document, layer: usize, i: usize) -> &mut stencilcraft_doc::Shape {
        let id = doc.layers[layer].members[i];
        doc.get_shape_mut(id).unwrap()
    }

    /// The first contour of one closed polygon offset by `delta`.
    fn ring_with(points: &[Point], delta: f64, options: &OffsetOptions) -> Vec<Point> {
        offset_contour(points, delta, options)
            .into_iter()
            .next()
            .map(|pl| pl.points)
            .unwrap_or_default()
    }

    /// [`ring_with`] with a miter join.
    fn ring(points: &[Point], delta: f64, miter_limit: f64) -> Vec<Point> {
        let options = OffsetOptions {
            join: JoinStyle::Miter,
            miter_limit,
        };
        ring_with(points, delta, &options)
    }

    fn square(size: f64) -> Vec<Point> {
        vec![
            Point::new(0.0, 0.0),
            Point::new(size, 0.0),
            Point::new(size, size),
            Point::new(0.0, size),
        ]
    }

    fn ccw_path(size: f64) -> kurbo::BezPath {
        let mut p = kurbo::BezPath::new();
        p.move_to(Point::new(0.0, 0.0));
        p.line_to(Point::new(size, 0.0));
        p.line_to(Point::new(size, size));
        p.line_to(Point::new(0.0, size));
        p.close_path();
        p
    }

    #[test]
    fn expand_square_keeps_count_and_grows() {
        let before = square(10.0);
        let after = ring(&before, 0.5, 4.0);
        assert_eq!(after.len(), 4);
        let b0 = bounds_of_points(&before).unwrap();
        let b1 = bounds_of_points(&after).unwrap();
        assert!(
            (b1.width() - (b0.width() + 1.0)).abs() < 1e-9,
            "{b0:?} → {b1:?}"
        );
        assert!((b1.height() - (b0.height() + 1.0)).abs() < 1e-9);
    }

    #[test]
    fn shrink_square_shrinks() {
        let after = ring(&square(10.0), -0.5, 4.0);
        let b1 = bounds_of_points(&after).unwrap();
        assert!((b1.width() - 9.0).abs() < 1e-9, "{b1:?}");
    }

    #[test]
    fn grows_regardless_of_winding() {
        let mut winding_flipped = square(10.0);
        winding_flipped.reverse();
        let after = ring(&winding_flipped, 0.5, 4.0);
        let b1 = bounds_of_points(&after).unwrap();
        assert!((b1.width() - 11.0).abs() < 1e-9, "{b1:?}");
    }

    #[test]
    fn miter_spike_is_bevelled() {
        // A needle-thin wedge would need an enormous miter; the clamp must hold.
        let wedge = vec![
            Point::new(0.0, 0.0),
            Point::new(10.0, 0.0),
            Point::new(0.0, 0.001),
        ];
        let after = ring(&wedge, 1.0, 4.0);
        let b = bounds_of_points(&after).unwrap();
        assert!(b.width() < 16.0, "miter blew up: {b:?}");
    }

    #[test]
    fn near_degenerate_edge_tolerated() {
        let mut pts = square(10.0);
        pts.insert(1, Point::new(3.0, 0.0));
        pts.insert(2, Point::new(3.0 + 1e-10, 0.0));
        let after = ring(&pts, 0.25, 4.0);
        let grown = bounds_of_points(&after).unwrap();
        assert!((grown.width() - 10.5).abs() < 1e-6, "{grown:?}");
    }

    #[test]
    fn document_apply_grows_every_shape() {
        let mut doc = Document {
            board: Board::default(),
            kerf: KerfSettings {
                width_mm: 0.2,
                apply_to_exports: false,
            },
            layers: vec![cut_layer()],
            next_shape_id: 1,
            ..Document::default()
        };
        doc.push_shape(0, ccw_path(50.0)).unwrap();
        doc.operations.push(cut_op(&doc));
        let out = apply(&doc, 4.0).unwrap();
        let before = member(&doc, 0, 0).bounds().unwrap();
        let after = member(&out, 0, 0).bounds().unwrap();
        assert!((after.width() - before.width() - 0.2).abs() < 1e-6);
        assert!((after.height() - before.height() - 0.2).abs() < 1e-6);
    }

    #[test]
    fn engrave_shapes_untouched() {
        let mut doc = Document::default();
        doc.operations.push(Operation {
            id: 1,
            name: "engrave".to_string(),
            kind: OperationKind::Engrave,
            settings: OperationSettings::default(),
            color: None,
            visible: true,
            locked: false,
            members: vec![1],
            icon: None,
        });
        doc.push_shape(0, ccw_path(50.0)).unwrap();
        doc.operations.push(cut_op(&doc));
        let original = member(&doc, 0, 0).path.clone();
        let out = apply(&doc, 4.0).unwrap();
        assert_eq!(member(&out, 0, 0).path, original);
    }

    #[test]
    fn nested_counter_moves_inward_while_outer_contour_expands() {
        let mut doc = Document {
            board: Board {
                width_mm: 120.0,
                height_mm: 120.0,
            },
            kerf: KerfSettings {
                width_mm: 0.4,
                apply_to_exports: true,
            },
            layers: vec![cut_layer()],
            next_shape_id: 1,
            ..Document::default()
        };
        doc.push_shape(0, ccw_path(100.0)).unwrap();
        doc.operations.push(cut_op(&doc));
        let mut counter = kurbo::BezPath::new();
        counter.move_to(Point::new(30.0, 30.0));
        counter.line_to(Point::new(70.0, 30.0));
        counter.line_to(Point::new(70.0, 70.0));
        counter.line_to(Point::new(30.0, 70.0));
        counter.close_path();
        // Both contours are deliberately one shape; they are subpaths, and the
        // inner one must move into the scrap rather than enlarge the hole.
        let mut compound = ccw_path(100.0);
        compound.extend(counter.elements().iter().copied());
        member_mut(&mut doc, 0, 0).path = compound;
        let compensated = apply(&doc, 4.0).unwrap();
        let polylines = Polyline::from_path(&member(&compensated, 0, 0).path);
        assert_eq!(polylines.len(), 2);
        let outer = bounds_of_points(&polylines[0].points).unwrap();
        let inner = bounds_of_points(&polylines[1].points).unwrap();
        assert!((outer.width() - 100.4).abs() < 1e-6, "outer: {outer:?}");
        assert!((inner.width() - 39.6).abs() < 1e-6, "counter: {inner:?}");
    }

    #[test]
    fn island_inside_a_counter_expands_again() {
        // Three nesting levels: outline (solid), its hole, and an island inside the
        // hole. The island is solid material again, so it grows even though it sits
        // inside two other contours.
        fn box_at(x0: f64, y0: f64, x1: f64, y1: f64) -> kurbo::BezPath {
            let mut p = kurbo::BezPath::new();
            p.move_to(Point::new(x0, y0));
            p.line_to(Point::new(x1, y0));
            p.line_to(Point::new(x1, y1));
            p.line_to(Point::new(x0, y1));
            p.close_path();
            p
        }
        let mut doc = Document {
            board: Board {
                width_mm: 120.0,
                height_mm: 120.0,
            },
            kerf: KerfSettings {
                width_mm: 0.4,
                apply_to_exports: true,
            },
            layers: vec![cut_layer()],
            next_shape_id: 1,
            ..Document::default()
        };
        let mut compound = box_at(0.0, 0.0, 100.0, 100.0);
        compound.extend(box_at(20.0, 20.0, 80.0, 80.0).elements().iter().copied());
        compound.extend(box_at(40.0, 40.0, 60.0, 60.0).elements().iter().copied());
        doc.push_shape(0, compound).unwrap();
        doc.operations.push(cut_op(&doc));

        let compensated = apply(&doc, 4.0).unwrap();
        let polylines = Polyline::from_path(&member(&compensated, 0, 0).path);
        assert_eq!(polylines.len(), 3);
        let widths: Vec<f64> = polylines
            .iter()
            .map(|pl| bounds_of_points(&pl.points).unwrap().width())
            .collect();
        assert!((widths[0] - 100.4).abs() < 1e-6, "outline: {widths:?}");
        assert!((widths[1] - 59.6).abs() < 1e-6, "hole: {widths:?}");
        assert!((widths[2] - 20.4).abs() < 1e-6, "island: {widths:?}");
    }

    /// Regular `sides`-gon centred on the origin, wound counter-clockwise.
    fn regular_polygon(sides: usize, radius: f64) -> kurbo::BezPath {
        let mut p = kurbo::BezPath::new();
        for i in 0..sides {
            let angle = std::f64::consts::TAU * i as f64 / sides as f64;
            let point = Point::new(radius * angle.cos(), radius * angle.sin());
            if i == 0 {
                p.move_to(point);
            } else {
                p.line_to(point);
            }
        }
        p.close_path();
        p
    }

    fn perimeter(points: &[Point]) -> f64 {
        (0..points.len())
            .map(|i| {
                let a = points[i];
                let b = points[(i + 1) % points.len()];
                (b - a).hypot()
            })
            .sum()
    }

    /// Compensates one closed path at `kerf_mm` and returns the resulting contour's
    /// area and the source perimeter.
    fn compensated_area(path: kurbo::BezPath, kerf_mm: f64, radius: f64) -> (f64, f64) {
        let mut doc = Document {
            board: Board {
                width_mm: radius * 4.0,
                height_mm: radius * 4.0,
            },
            kerf: KerfSettings {
                width_mm: kerf_mm,
                apply_to_exports: kerf_mm > 0.0,
            },
            layers: vec![cut_layer()],
            next_shape_id: 1,
            ..Document::default()
        };
        let source = Polyline::from_path(&path);
        let source_perimeter = perimeter(&source[0].points);
        doc.push_shape(0, path).unwrap();
        doc.operations.push(cut_op(&doc));
        let compensated = apply(&doc, 4.0).unwrap();
        let out = Polyline::from_path(&member(&compensated, 0, 0).path);
        assert_eq!(out.len(), 1, "one closed contour in, one out");
        assert!(out[0].closed);
        for point in &out[0].points {
            assert!(
                point.x.is_finite() && point.y.is_finite(),
                "finite vertex: {point:?}"
            );
        }
        (signed_area(&out[0].points).abs(), source_perimeter)
    }

    #[test]
    fn convex_area_grows_with_every_kerf() {
        // Convexity makes kerf compensation unambiguous (every vertex moves outward),
        // so the area must be strictly increasing in kerf width — from triangles to
        // a many-sided near-circle, and from small to large shapes.
        for sides in [3usize, 4, 5, 8, 16, 64] {
            for radius in [5.0, 25.0, 120.0] {
                let mut previous = 0.0;
                for kerf in [0.0, 0.05, 0.2, 0.6, 1.0] {
                    let (area, _) = compensated_area(regular_polygon(sides, radius), kerf, radius);
                    assert!(
                        area > previous,
                        "{sides}-gon r={radius}: kerf {kerf} gave area {area}, not more than {previous}"
                    );
                    previous = area;
                }
            }
        }
    }

    #[test]
    fn small_kerf_grows_area_by_half_its_perimeter() {
        // First-order geometry: offsetting a contour by d adds roughly perimeter × d
        // of area. A hairline kerf is where that linear estimate is tight, so it is a
        // useful check that the offset distance is really kerf/2 and not, say, kerf.
        for sides in [4usize, 8, 32] {
            let radius = 40.0;
            let kerf = 0.05;
            let (base_area, base_perimeter) =
                compensated_area(regular_polygon(sides, radius), 0.0, radius);
            let (grown, _) = compensated_area(regular_polygon(sides, radius), kerf, radius);
            let expected = base_area + base_perimeter * kerf / 2.0;
            let error = (grown - expected).abs() / expected;
            assert!(
                error < 0.05,
                "{sides}-gon: area {grown} vs {expected} ({:.1}% off)",
                error * 100.0
            );
        }
    }

    #[test]
    fn convex_vertices_move_at_least_half_the_kerf_outward() {
        for sides in [3usize, 6, 24] {
            let radius = 30.0;
            let compensated = {
                let mut doc = Document {
                    board: Board {
                        width_mm: radius * 4.0,
                        height_mm: radius * 4.0,
                    },
                    kerf: KerfSettings {
                        width_mm: 0.8,
                        apply_to_exports: true,
                    },
                    layers: vec![cut_layer()],
                    next_shape_id: 1,
                    ..Document::default()
                };
                doc.push_shape(0, regular_polygon(sides, radius)).unwrap();
                doc.operations.push(cut_op(&doc));
                let out = apply(&doc, 4.0).unwrap();
                Polyline::from_path(&member(&out, 0, 0).path)
            };
            assert_eq!(compensated[0].points.len(), sides, "no vertices invented");
            for point in &compensated[0].points {
                let distance = point.to_vec2().hypot();
                assert!(
                    distance > radius,
                    "{sides}-gon vertex at {distance} did not move out from {radius}"
                );
                // Miter joins extend the corner by 1/cos(π/sides) times d.
                let mitered = radius + 0.4 / (std::f64::consts::PI / sides as f64).cos();
                assert!(
                    (distance - mitered).abs() < 1e-6,
                    "{sides}-gon vertex at {distance}, expected {mitered}"
                );
            }
        }
    }

    #[test]
    fn negative_kerf_is_rejected() {
        let mut doc = Document::default();
        doc.kerf.width_mm = -1.0;
        assert!(matches!(apply(&doc, 4.0), Err(KerfError::Invalid(_))));
    }

    fn with(join: JoinStyle) -> OffsetOptions {
        OffsetOptions {
            join,
            ..OffsetOptions::default()
        }
    }

    /// Deterministic convex polygons: regular n-gons plus irregular ones made by
    /// sorting pseudo-random angles on an ellipse.
    fn convex_polygons() -> Vec<Vec<Point>> {
        let mut out: Vec<Vec<Point>> = [3usize, 4, 5, 8, 16, 64]
            .iter()
            .map(|&sides| {
                Polyline::from_path(&regular_polygon(sides, 20.0))[0]
                    .points
                    .clone()
            })
            .collect();
        let mut seed: u64 = 0x5eed;
        for _ in 0..40 {
            let mut angles: Vec<f64> = (0..3 + (seed % 9) as usize)
                .map(|_| {
                    seed = seed
                        .wrapping_mul(6364136223846793005)
                        .wrapping_add(1442695040888963407);
                    (seed >> 11) as f64 / (1u64 << 53) as f64 * std::f64::consts::TAU
                })
                .collect();
            angles.sort_by(f64::total_cmp);
            angles.dedup_by(|a, b| (*a - *b).abs() < 1e-3);
            if angles.len() < 3 {
                continue;
            }
            let (rx, ry) = (5.0 + (seed % 40) as f64, 3.0 + (seed % 17) as f64);
            out.push(
                angles
                    .iter()
                    .map(|a| Point::new(rx * a.cos(), ry * a.sin()))
                    .collect(),
            );
        }
        out
    }

    #[test]
    fn growing_closes_a_slot_narrower_than_twice_the_distance() {
        // A 10 × 10 block with a 0.4 mm slot cut down from the top to y = 2.
        let slotted = [
            Point::new(0.0, 0.0),
            Point::new(10.0, 0.0),
            Point::new(10.0, 10.0),
            Point::new(5.2, 10.0),
            Point::new(5.2, 2.0),
            Point::new(4.8, 2.0),
            Point::new(4.8, 10.0),
            Point::new(0.0, 10.0),
        ];
        let mut path = kurbo::BezPath::new();
        for (n, p) in slotted.iter().enumerate() {
            if n == 0 {
                path.move_to(*p);
            } else {
                path.line_to(*p);
            }
        }
        path.close_path();
        let grown =
            Polyline::from_path(&offset_path(&path, 0.5, &OffsetOptions::default()).unwrap());
        assert_eq!(grown.len(), 1, "one outline, no slivers: {grown:?}");
        let outline = &grown[0].points;
        assert!(
            in_ring(&Point::new(5.0, 6.0), outline),
            "the slot stayed open"
        );
        assert!(signed_area(outline).abs() > 11.0 * 11.0 - 1e-3);
    }

    #[test]
    fn miter_stays_the_default() {
        assert_eq!(OffsetOptions::default().join, JoinStyle::Miter);
        assert_eq!(OffsetOptions::default().miter_limit, 4.0);
    }

    #[test]
    fn round_join_area_is_monotonic_in_distance() {
        for polygon in convex_polygons() {
            let mut previous = signed_area(&polygon).abs();
            for distance in [0.05, 0.2, 0.6, 1.0, 2.5, 6.0] {
                let out = ring_with(&polygon, distance, &with(JoinStyle::Round));
                let area = signed_area(&out).abs();
                assert!(area > previous, "d={distance}: {area} <= {previous}");
                previous = area;
            }
        }
    }

    #[test]
    fn round_join_area_never_exceeds_miter_and_bevel_never_exceeds_round() {
        for polygon in convex_polygons() {
            for distance in [0.1, 1.0, 4.0] {
                // An unclipped miter: past the corner limit a miter collapses to a
                // point inside the round arc, so the bound only holds without one.
                let area = |join| {
                    let options = OffsetOptions {
                        join,
                        miter_limit: 1e6,
                    };
                    signed_area(&ring_with(&polygon, distance, &options)).abs()
                };
                let (miter, round, bevel) = (
                    area(JoinStyle::Miter),
                    area(JoinStyle::Round),
                    area(JoinStyle::Bevel),
                );
                // The stroker fits joins to within STROKE_TOL (1 µm) along the outline.
                let slack = 1e-3 * (perimeter(&polygon) + std::f64::consts::TAU * distance);
                assert!(round <= miter + slack, "round {round} > miter {miter}");
                assert!(bevel <= round + slack, "bevel {bevel} > round {round}");
            }
        }
    }

    #[test]
    fn round_join_square_matches_the_rounded_rectangle() {
        let (size, d) = (10.0, 2.0);
        let out = ring_with(&square(size), d, &with(JoinStyle::Round));
        let b = bounds_of_points(&out).unwrap();
        assert!((b.width() - (size + 2.0 * d)).abs() < 1e-9, "{b:?}");
        // Every arc vertex sits exactly d from its corner.
        let expected = size * size + 4.0 * size * d + std::f64::consts::PI * d * d;
        let area = signed_area(&out).abs();
        assert!(
            (area - expected).abs() / expected < 0.005,
            "{area} vs {expected}"
        );
        let bevel = ring_with(&square(size), d, &with(JoinStyle::Bevel));
        assert_eq!(bevel.len(), 8, "two vertices per bevelled corner");
        let bevel_area = size * size + 4.0 * size * d + 2.0 * d * d;
        assert!((signed_area(&bevel).abs() - bevel_area).abs() < 1e-9);
    }

    #[test]
    fn corner_limit_controls_when_a_miter_is_clipped() {
        // A 90° corner needs a miter of √2 × d: a limit of 1.2 clips it, 1.5 keeps it.
        let clipped = ring(&square(10.0), 1.0, 1.2);
        let kept = ring(&square(10.0), 1.0, 1.5);
        // A clipped miter is bevelled: the corners are cut, the edges keep their offset.
        assert!(signed_area(&clipped).abs() < signed_area(&kept).abs() - 1e-6);
        assert!((signed_area(&kept).abs() - 144.0).abs() < 1e-6);
    }

    #[test]
    fn internal_offset_shrinks_outlines_grows_holes_and_rounds_reflex_corners() {
        let mut compound = ccw_path(100.0);
        let mut hole = kurbo::BezPath::new();
        hole.move_to(Point::new(30.0, 30.0));
        hole.line_to(Point::new(70.0, 30.0));
        hole.line_to(Point::new(70.0, 70.0));
        hole.line_to(Point::new(30.0, 70.0));
        hole.close_path();
        compound.extend(hole.elements().iter().copied());
        let out = offset_path(&compound, -2.0, &with(JoinStyle::Round)).unwrap();
        let lines = Polyline::from_path(&out);
        let outer = bounds_of_points(&lines[0].points).unwrap();
        let inner = bounds_of_points(&lines[1].points).unwrap();
        assert!((outer.width() - 96.0).abs() < 1e-9, "{outer:?}");
        assert!((inner.width() - 44.0).abs() < 1e-9, "{inner:?}");
        // Shrinking: the outline's convex corners close up (4 vertices), the hole's
        // corners open and get arcs.
        assert_eq!(lines[0].points.len(), 4);
        assert!(lines[1].points.len() > 4);

        // An L shape's one reflex corner opens when shrinking: round adds an arc there.
        let l_shape = vec![
            Point::new(0.0, 0.0),
            Point::new(20.0, 0.0),
            Point::new(20.0, 10.0),
            Point::new(10.0, 10.0),
            Point::new(10.0, 20.0),
            Point::new(0.0, 20.0),
        ];
        let miter = ring_with(&l_shape, -1.0, &with(JoinStyle::Miter));
        let round = ring_with(&l_shape, -1.0, &with(JoinStyle::Round));
        assert_eq!(miter.len(), 6);
        assert!(round.len() > 6);
        // The miter point overshoots into the material; the arc keeps exactly 1 mm
        // from the corner, so the round result is the larger (exact) shrink.
        assert!(signed_area(&round).abs() > signed_area(&miter).abs());
        // Every vertex near the reflex corner is on the arc (a miter would put one at √2).
        let near: Vec<f64> = round
            .iter()
            .map(|point| (*point - Point::new(10.0, 10.0)).hypot())
            .filter(|to_corner| *to_corner < 1.2)
            .collect();
        assert!(near.len() >= 2, "no arc at the reflex corner: {round:?}");
        for to_corner in near {
            assert!((to_corner - 1.0).abs() < 1e-3, "{to_corner}");
        }
    }

    #[test]
    fn bad_offset_options_are_errors() {
        let path = ccw_path(10.0);
        for limit in [f64::NAN, f64::INFINITY, 0.5, -3.0] {
            let options = OffsetOptions {
                join: JoinStyle::Miter,
                miter_limit: limit,
            };
            assert!(offset_path(&path, 1.0, &options).is_err(), "limit {limit}");
            assert!(apply_with(&Document::default(), &options).is_err());
        }
        for distance in [f64::NAN, f64::INFINITY] {
            assert!(offset_path(&path, distance, &OffsetOptions::default()).is_err());
        }
        assert_eq!(JoinStyle::parse("round"), Some(JoinStyle::Round));
        assert_eq!(JoinStyle::parse("bevel"), Some(JoinStyle::Bevel));
        assert_eq!(JoinStyle::parse("miter"), Some(JoinStyle::Miter));
        assert_eq!(JoinStyle::parse("spiky"), None);
    }

    #[test]
    fn apply_for_export_respects_per_op_kerf_dedups_and_preserves_curves_at_zero() {
        let mut doc = Document::default();
        let mut circle = kurbo::BezPath::new();
        circle.move_to((20.0, 10.0));
        circle.curve_to((20.0, 15.5), (15.5, 20.0), (10.0, 20.0));
        circle.curve_to((4.5, 20.0), (0.0, 15.5), (0.0, 10.0));
        circle.curve_to((0.0, 4.5), (4.5, 0.0), (10.0, 0.0));
        circle.curve_to((15.5, 0.0), (20.0, 4.5), (20.0, 10.0));
        circle.close_path();
        let shape_id = doc.push_shape(0, circle.clone()).unwrap().id;
        doc.operations = vec![
            stencilcraft_doc::Operation {
                id: 1,
                name: "Cut 1".into(),
                kind: OperationKind::Cut,
                settings: Default::default(),
                color: None,
                visible: true,
                locked: false,
                members: vec![shape_id],
                icon: None,
            },
            stencilcraft_doc::Operation {
                id: 2,
                name: "Cut 2".into(),
                kind: OperationKind::Cut,
                settings: Default::default(),
                color: None,
                visible: true,
                locked: false,
                members: vec![shape_id],
                icon: None,
            },
        ];

        let untouched = apply_for_export(&doc, &OffsetOptions::default()).unwrap();
        assert!(matches!(untouched, std::borrow::Cow::Borrowed(_)));
        assert_eq!(untouched.get_shape(shape_id).unwrap().path, circle);

        doc.operations[0].settings.kerf_mm = 0.4;
        doc.operations[1].settings.kerf_mm = 0.4;
        let single_op = {
            let mut d = doc.clone();
            d.operations.pop();
            apply_for_export(&d, &OffsetOptions::default())
                .unwrap()
                .into_owned()
        };
        let dual_op = apply_for_export(&doc, &OffsetOptions::default()).unwrap();
        let b1 = single_op.get_shape(shape_id).unwrap().bounds().unwrap();
        let b2 = dual_op.get_shape(shape_id).unwrap().bounds().unwrap();
        assert!((b1.width() - b2.width()).abs() < 1e-6 && b2.width() > 20.3);
    }
}
