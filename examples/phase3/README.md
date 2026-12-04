# Phase 3 UAT fixture — per-operation laser output

`operations-mixed.stencilcraft` is a code-generated document that exercises the Phase 3
contract: each laser operation emits its own power, feed and passes; operations whose tool
has no G-code driver are skipped with exactly one warning each and never burned as laser
passes; a Cut in the same document still emits.

| Operation | Kind | Expected export |
| --- | --- | --- |
| `cut square` | Cut | Two passes at `S700`, `F600`, closed square. |
| `engrave line` | Engrave | Engrave defaults to Fill: a closed 30 × 8 mm band at `S250`, `F3000`, swept into scan lines. |
| `score line` | Score | One comment line and one warning; no burn. |
| `pen line` | Draw | One comment line and one warning; no burn. |
| `punch hole` | Punch | One comment line and one warning; no burn. |
| `print line` | Print & cut | One comment line and one warning; no burn. |

`expected/operations-mixed.gcode` is the deterministic CLI export with default G-code
settings.

## CLI

```sh
cargo run -p stencilcraft-cli -- run \
  --in examples/phase3/operations-mixed.stencilcraft \
  --export /tmp/operations-mixed.gcode
diff /tmp/operations-mixed.gcode examples/phase3/expected/operations-mixed.gcode
```

Expect four `warning:` lines on stderr, one per driverless operation, and no `G1` move
between a skipped operation's comment and the next operation.

## Desktop

1. `cargo run -p stencilcraft` and open the file.
2. Select `cut square`; Operation settings show power 70 %, speed 600 mm/min, 2 passes.
3. Export G-code; the preview marks the four driverless operations as skipped with the
   same reasons as the warnings.
4. Link one operation to a profile and confirm the settings are applied.

## MCP

```json
{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"doc_open","arguments":{"path":"examples/phase3/operations-mixed.stencilcraft"}}}
{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"export_gcode","arguments":{"path":"/tmp/operations-mixed.gcode"}}}
```

`warnings` lists the same four entries and the file matches the golden export.
