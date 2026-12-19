# ADR 0005: Weston becomes the Gherkin runner, and the kittest runner is retired

- **Status: proposed** (needs the operator's yes; the plan below is what that yes buys)
- **Date:** 2026-12-07
- **Deciders:** operator

## Context

[ADR 0004](0004-weston-end-to-end-gate.md) put a real-window gate beside the existing one and left
the Gherkin scenarios of `specs/features` on `egui_kittest`. The operator's judgement after the first
scenarios: kittest is not mature enough next to Weston. The evidence in the repository:

- A kittest scenario mounts one or two panels in a harness (`boot`, `boot_profiles`, `boot_menu`, ...,
  ten boot functions), so the shell, the dock, the canvas, the menu bar and a real pointer are absent.
  Passing says the panel's logic is right, not that a person can use it.
- `specs.rs` is 1,566 lines and `ui_e2e.rs` carries `raw_click_*` and `drag_row_*` helpers that exist
  because the harness's own click did not reproduce what a pointer does. That is the harness being
  worked around.
- The Weston run found in its first hour a defect no kittest scenario could (a corner drag that dropped its
  proportional rule once the pointer left the handle) and a driver rule set (hover before press, press and
  release on consecutive frames, wait for the view to settle) that the harness hides.

## Decision (proposed)

Every UI scenario of `specs/features` runs on Weston, with the same `.feature` text. When all of them
do, the kittest Gherkin runner (`specs.rs`) and the boot functions only it uses are deleted. One source of
truth per scenario, never a kittest copy and a Weston copy.

The 14 kittest tests of `ui_e2e.rs` are not in this decision, nor are the unit tests of the other app
modules that mount no panel. They are reviewed in the last wave: a user journey moves to a scenario, a pure
rendering or logic assertion stays a unit test.

## The inventory (what has to move)

| Feature | Scenarios | Steps | What its steps do |
|---|---|---|---|
| `operations_panel` | 23 | 123 | select, expand, rename, recolour, set power and kind, double-click rows, drag and shift-drag member rows |
| `profiles_panel` | 10 | 79 | click profiles and swatches, the palette and colour picker, link glyphs, dialog buttons |
| `geometry_panel` | 10 | 48 | click geometry rows, expand groups, select on the canvas, bulk actions |
| `operation_assignment` | 7 | 38 | drag a geometry row or a placed image onto an operation row |
| `menus_and_panels` | 2 | 6 | open menus, choose items, reach the G-code preview |
| `inspector` | 2 (`@gap`) | 8 | the inspector header and operation |
| `bulk_operations` | 1 | 6 | the bulk confirm threshold |
| **Total** | **55 (53 baseline, 2 gaps)** | **308** | |

The 308 steps are 125 distinct sentences once numbers are blanked. Counted by sentence: a nested fixture
with two groups 48 (Given, across the features), an operation over three shapes 17, `all groups are
expanded` 11, an operation over two shapes 10, `I select operation N` 10, then a long tail of one to seven
uses. The counts per sentence family in the table below are what sizes each wave, not the totals.

## How each kind of step moves

| Sentence family | kittest today | On Weston |
|---|---|---|
| `I click "X"`, `"X" is on screen`, `... is not on screen`, `a label containing "…"`, `the operations panel shows "…"` | accessibility-tree lookup in the harness | `ui.find` and a click at the control's centre (done in `steps.rs`) |
| `Given` fixtures: a nested fixture with groups, an operation over shapes, a raster operation over an image, a placed image | engine commands on the app held by the harness | the same engine commands over `--control` (the channel already exposes the engine: `group.create`, `layer.*`, `image.*`, ...), or a fixture document opened by `Given the app shows` |
| `I select / expand / rename / delete operation N`, `I set the power to N`, `I set operation N to kind "…"` | harness clicks on rows and fields | `ui.find` of the row (`within` the Operations panel) and pointer events; typing needs a `text` event |
| `I double-click …`, `I drag … onto …`, `I shift-drag …` | `raw_*` helpers | `ui.input` with a `double_click`, a `drag` macro (hover, press, steps, release) and event modifiers |
| `the document has N operations`, `operation N has members …`, `… has kind / colour / power`, `shape N is selected`, `the highlighted shapes are …`, `the status says "…"` | reads `StencilApp` directly | one new `app.state` method returning the operations, shapes, groups, selection, highlight and status |
| `the dry run has a burn move`, `the G-code preview is open` | engine call and panel state | `machine.dry_run` over the control port; `ui.find` for the preview |

## Waves

Each wave ends with its features green on Weston and their kittest steps deleted (a scenario is never
run twice). `cargo xtask e2e --report` (new) lists, per feature, the scenarios the Weston runner can run
and the sentences it does not know yet: the progress meter.

0. **Done:** `ui.input` and `ui.state`, `ui.find` from `craft-automation`, the session, two scenarios,
   `cargo xtask e2e`.
1. **Foundations.** `app.state`; event modifiers, `double_click` and `drag`; a `text` event; a
   `Background` in the parser and the runner (`inspector.feature` uses one); `Given` fixtures through
   engine commands; a scenario reuses the app (reset by opening its fixture) so a feature does not pay
   start-up per scenario; the migration mechanism (below); the runner reads `specs/features` and fails a
   migrated scenario whose sentence it does not know (an unmigrated one is reported, not failed). Moves
   `bulk_operations` and `inspector` (the `@gap` report is regenerated from the Weston run).

   **How a scenario migrates.** The scenario line carries `@weston`; a feature line may carry it to
   migrate every scenario it holds. The tag is the one state both runners read: the Weston runner runs
   the tagged scenarios and fails one with an unknown sentence, and the kittest runner in `specs.rs`
   skips any scenario or feature carrying it. The same wave that moves a feature's text adds the tag and
   deletes that feature's kittest steps, so a scenario never runs on both runners and a migrated one
   cannot pass unnoticed.
2. **Operations panel** (25 scenarios, the largest and the one with the pointer work).
3. **Geometry panel and assignment** (12 + 8): row clicks, groups, canvas selection, row-to-row drags,
   the placed image.
4. **Profiles panel and menus** (16 + 3): colour picker, palette, link glyph, dialogs, menus and the
   G-code preview.
5. **Retire.** Delete the kittest runner and the boot functions only it used, review the 14 kittest
   tests of `ui_e2e.rs`, move `specs/README.md` and `docs/development.md` to Weston only, CI job in
   `craft-common-actions` (`weston`, `mesa-vulkan-drivers`, `cargo xtask e2e`).

## Risks and what answers them

- **Time.** Measured today: the two current scenarios take about 30 s in total, nearly all start-up. At 55
  scenarios that is about 14 minutes serial against about 3 seconds for the same scenarios on kittest. Answers: reuse one app per
  feature (reset between scenarios), run several sessions in parallel (each has its own socket, port and homes
  already), and a budget of 6 minutes for the whole suite that the gate fails above. If the budget cannot be
  met, the fast path stays: a scenario tagged `@fast` may run in-process for local loops, but the gate runs all.
- **Flakiness.** The driver rules (hover before press, a click is one request, settle frames, wait for a steady
  view) are in `session.rs` and `e2e_bridge.rs`; a scenario that needs a sleep is a bug in them, not in the scenario.
- **Ambiguous names.** Several controls share a name ("Cut" is an operation, a profile and a menu item). `role`
  and `within` disambiguate; a step that matches more than one control fails and says so.
- **Lavapipe is not a GPU.** Rendering differences do not matter to these scenarios (they assert on the
  access tree and the document), and screenshots are evidence on failure, not oracles.
- **A step that cannot be driven by a pointer** (a control with no accessible name, a hit area too small) is
  a finding about the app and goes to the UI gaps list, not around the runner.

## Definition of done

All 55 scenarios run on Weston with the text they have today, each carrying `@weston`; the gap report
matches the one in `specs/GAPS.md`; `specs.rs` and its boot functions are gone; `cargo xtask ci` is
unchanged and needs no compositor; `cargo xtask e2e` stays under its budget on the CI runner.
