# Phase 6 UAT fixtures — sweep Fill and Raster

Eight small documents that exercise the Phase 6 Fill sweep and Raster image paths.
Open them in the desktop app, run them through the CLI, or drive them over MCP.
Every file is generated from code and contains only original geometry and pixels.

| File | What it shows |
| --- | --- |
| `sweep-fill.stencilcraft` | An Engrave set to Fill overhead with 2 mm lines, 1 mm overscan, serpentine. |
| `sweep-crosshatch.stencilcraft` | The same square filled at 45° with cross hatch on. |
| `sweep-shallow-edge.stencilcraft` | A 1.2 mm strip, narrower than two line intervals: one middle line. |
| `fill-open-path.stencilcraft` | An open 4-point square with Fill: warns and emits no burn move. |
| `raster-gradient.stencilcraft` | An 8×8 grayscale gradient placed at 16 mm and Rastered to power. |
| `raster-missing-image.stencilcraft` | A Raster operation with no image: warns and emits no strokes. |
| `raster-photo.stencilcraft` | A 12 × 12 RGBA PNG written by `make-raster-photo` (dark, mid and light bands, transparent right column) imported as an image, then Rastered at a 1 mm interval: one scanline per pixel row, power following the row. |

`raster-photo.stencilcraft` is generated: `cargo run -p stencilcraft-cli --bin
make-raster-photo` rewrites the document and its golden, so review the diff by hand. The
PNG goes through the same import path a user's file takes.

`expected/*.gcode` are the deterministic CLI exports for the files that emit
strokes; `configure` the same default G-code settings and compare byte for byte.
`fill-open-path` has a golden too: it proves the open path is skipped, not traced.

## Desktop

1. `cargo run -p stencilcraft`
2. **File ▸ Open** `examples/phase6/sweep-fill.stencilcraft`.
3. Select the operation, open **Operation settings**, and confirm the Fill fields
   (interval, angle, overscan, flatten tolerance, serpentine, cross hatch).
4. Switch the strategy to Raster and back; confirm members survive and the Fill
   block is seeded.
5. **Export G-code** and compare the preview paths to the strokes in the file.

## CLI

```sh
cargo run -p stencilcraft-cli -- run \
  --in examples/phase6/sweep-fill.stencilcraft \
  --export /tmp/sweep-fill.gcode
diff /tmp/sweep-fill.gcode examples/phase6/expected/sweep-fill.gcode
```

Repeat with `sweep-crosshatch`, `sweep-shallow-edge` and `raster-gradient`.
`raster-missing-image` must print `warning: operation no image: raster has no image`
and write no `G1` burn move.

## MCP

Start `cargo run -p stencilcraft-cli -- mcp` and send:

```json
{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"doc_open","arguments":{"path":"examples/phase6/raster-gradient.stencilcraft"}}}
{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"export_gcode","arguments":{"path":"/tmp/raster-gradient.gcode"}}}
```

The result lists `warnings` (empty for this fixture) and the file must match the
golden export.

## Regenerating goldens

Goldens are stable because the default `GcodeSettings` and the fixture geometry
are fixed. After an intentional output change:

```sh
for f in sweep-fill sweep-crosshatch sweep-shallow-edge raster-gradient; do
  cargo run -p stencilcraft-cli -- run \
    --in examples/phase6/$f.stencilcraft \
    --export examples/phase6/expected/$f.gcode
done
```
