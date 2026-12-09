# What stays local, and what craft-libs could host

[AGENTS.md](../AGENTS.md) rule 9: reusable parsers, codecs, protocols and widgets live in
storytold/craft-libs; this app keeps its own policy. This file is the ledger that rule leaves
open, one row per crate. The delegation gate (`craft-common-actions/actions/delegation`) fails a
local crate with no row, or one that copies a package name craft-libs already provides.

Verdicts: **local** stays here (the Reason names the admission test it fails today, RFC-0010 §2);
**candidate** is craft-libs' business (Candidate names the crate); **promote** has a craft-libs pull
request open or merged (Candidate links it).

| Path | Verdict | Candidate | Reason |
|---|---|---|---|
| `apps/stencilcraft` | local | — | This app's panels, menus and document session. The shared control surface is `craft-automation`'s, not ours (below). |
| `apps/stencilcraft-cli` | local | — | The verbs, flags and MCP wiring of this app. |
| `crates/craft-stencilcraft-document` | promote | https://github.com/storytold/craft-libs/pull/5292 | A vendored copy of the craft-libs crate of the same name, so the laser work is not blocked on the merge. Delete it and depend on the rev when #5292 merges. |
| `crates/dispatch` | local | — | One consumer: tool and strategy dispatch for this app's output. Admit it when a second app dispatches tools. |
| `crates/doc` | local | — | This app's format dispatch and recovery. The shared format is `craft-stencilcraft-format`. |
| `crates/dxf` | local | — | Adapter: builds `craft-dxf`'s input from a StencilCraft document. |
| `crates/engine` | local | — | The command model and the undo history of this document. |
| `crates/gcode` | candidate | craft-gcode | A Grbl writer with reply and export parsers is reusable codec work. Moves when `craft-gcode` takes an operation's power, feed and passes without app types. |
| `crates/generate` | local | — | The effect catalogue (hatch, stipple, rhinestones, struts, puzzles, warps) is this app's design domain. |
| `crates/geom` | candidate | craft-geom | kurbo re-exports, millimetre helpers and flattening belong to `craft-geom`; folds in when the app can drop its own copy. |
| `crates/import` | local | — | Adapter: maps `craft-file-import`'s results onto this document. |
| `crates/kerf` | candidate | craft-pathops | Contour offsetting is pathops' work; the compensation policy moves once pathops exposes it. |
| `crates/layout` | local | — | Cut production policy: mats, cut jobs, Print Then Cut. The packer itself is already `craft-nest`. |
| `crates/machine` | local | — | The vendor registry and its capabilities are this app's data; the protocols come from `craft-plotter`. |
| `crates/mcp` | local | — | Session core over `craft-mcp` and `craft-jsonrpc`; the method table is this app's. |
| `crates/pdf` | local | — | Adapter over `craft-pdf`. |
| `crates/raster` | local | — | Adapter over `craft-raster-codecs`: placement and tracing policy for this document. |
| `crates/scan` | candidate | craft-raster-codecs | Pure scan-line and raster algorithms. The codec crate is their home once it takes sweep and dither. |
| `crates/studio` | local | — | Adapter over `craft-silhouette-studio`. |
| `crates/svg` | local | — | Adapter over `craft-svg` and `svg-paths`. |
| `crates/testkit` | candidate | craft-testkit | Sample documents and helpers overlap `craft-testkit`'s support; fold in when the samples stop naming app types. |
| `crates/tiling` | local | — | Tiling an oversized artboard into physical sheets is this app's cut-production policy. |
| `crates/ui-egui` | local | — | The egui frontend for this document: canvas painting and panels, over `craft-ui`. |

## Duplication to unwind

`apps/stencilcraft/src/control.rs` grows a control surface of its own (`ui.find`, `ui.input`,
`ui.state`, screenshots) while `craft-automation` — already at the rev this workspace pins —
drives a running app with the same vocabulary: `ui.find` with `name`, `role`, `within` and
`index` over the kept accessibility tree, synthetic `Move`, `Drag`, `Wheel`, `KeyPress` and
`Click`, and a bounded screenshot queue. The app's `--control` should be the shared channel with
an app method table on top, not a second implementation. `ui.state` (operations, picks, view) is
document state and stays here; the rest moves to `craft-automation` in its own pull request.
