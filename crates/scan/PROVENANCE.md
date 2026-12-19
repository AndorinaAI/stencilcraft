# Provenance

The behaviour spec for this crate was written from first principles. Its constraints are
restated here so the crate stands on its own:

- Scan lines come from edge crossings of a flattened polygon at a fixed line interval;
  lines are anchored at the minimum offset plus half an interval and clipped to the
  polygon with the even-odd rule (holes stay empty).
- A vertex exactly on a scan offset is counted once; a top edge on the offset is
  excluded, a bottom edge included, so adjacent lines neither double nor lose a vertex.
- Cross hatch runs a second family at the configured angle; serpentine reverses every
  other line; overscan extends each powered run past the region with the beam off.
- Raster samples each image pixel's luminance at the raster line interval into power,
  with threshold, ordered (Bayer) and Floyd–Steinberg error-diffusion modes.
- Sweep and raster reject non-finite parameters and inputs, bound the flattening work,
  the scan-line total per operation and the source-pixel count before allocating.

No code, text, asset or fixture from LaserWeb, LaserWeb4, or any GPL, LGPL or AGPL
source was read or copied. Nothing under `refs/LaserWeb4` was read.

The algorithms are standard published techniques: scan conversion by edge crossings,
ordered (Bayer) dithering and error diffusion. Public descriptions include the
[Bayer matrix](https://en.wikipedia.org/wiki/Ordered_dithering) and
[Floyd–Steinberg dithering](https://en.wikipedia.org/wiki/Floyd%E2%80%93Steinberg_dithering).
The implementations are ours. Test fixtures are generated in code, not copied from
another product; the crate's tests in `src/` and `tests/it/` pin the constraints above.

Library decisions:

- `kurbo` (already in the workspace) flattens curves and carries the geometry
  types.
- `geo` and `i_overlay` were considered and rejected: more weight than the job
  needs.
- `stencilcraft-generate`'s `clip_polyline` and `hatch` are not reused: `hatch`
  centres lines in the bounds instead of anchoring them at the minimum offset
  plus half an interval, and neither has the half-open vertex rule, ordering or
  overscan this phase needs.
