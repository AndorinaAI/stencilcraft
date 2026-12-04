# Provenance

The behaviour spec for this crate is original, written from first principles in
`.planning/phases/06-laser-sweep-fill-and-raster/06-SPEC.md`.

No code, text, asset or fixture from LaserWeb, LaserWeb4, or any GPL, LGPL or
AGPL source was read or copied. Nothing under `refs/LaserWeb4` was read.

The algorithms are standard published techniques: scan conversion by edge
crossings, ordered (Bayer) dithering and error diffusion. The implementations are
ours. Test fixtures are generated in code, not copied from another product.

Library decisions:

- `kurbo` (already in the workspace) flattens curves and carries the geometry
  types.
- `geo` and `i_overlay` were considered and rejected: more weight than the job
  needs.
- `stencilcraft-generate`'s `clip_polyline` and `hatch` are not reused: `hatch`
  centres lines in the bounds instead of anchoring them at the minimum offset
  plus half an interval, and neither has the half-open vertex rule, ordering or
  overscan this phase needs.
