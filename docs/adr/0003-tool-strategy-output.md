# ADR 0003: Tool/strategy output ownership and non-laser policy

- **Status: accepted**
- **Date:** 2026-12-02 (decided; stub created 2026-11-30)
- **Phase:** 3 (Per-Operation Laser Output)
- **Deciders:** operator

## Context

Phase 3 adds tool + strategy emission (OUT-06) and profile reuse of tool/strategy
definitions (OUT-07). Two questions block the code that depends on them:

1. **Ownership** — whether StencilCraft owns the per-operation output pipeline, or the
   local `rustfactor` lab does (portable dispatch).
2. **Non-laser policy** — how the G-code exporter treats operations whose tool has no
   driver (Score/Creaser, Draw/Pen, Punch/Punch, PrintThenCut/Print): skip with a warning,
   or keep emitting them as laser passes until a real driver exists.

Two axes already exist in craft-libs: `Process` (Laser, Mill, Knife, Pen, Creaser, Punch,
Print) and `Strategy` (Line, Fill, Pocket, Drill, Score, KissCut, DieCut, Perforate, Guide).
`OperationKind::process()` and `OperationKind::strategy()` pair each of the nine non-Guide
kinds with a unique (process, strategy) combination, so the kind and the pair are in
one-to-one correspondence. Today `crates/gcode/src/lib.rs` walks `doc.operations` in order
and emits member shapes, but power, feed and passes are global (`GcodeSettings`);
`OperationSettings` is never read, and every non-Guide operation — Score included — is
emitted as a laser pass.

The answers below were given by the operator on 2026-12-02. Plans 03-04, 03-05, 03-06 and
03-09 read this file first and stop unless the answers are recorded here. No reply is not
consent.

## Operator decisions (2026-12-02)

Recorded verbatim:

> Decision 1 (ownership, OUT-01..OUT-06) = **1A**: StencilCraft owns the Phase 3 output
> pipeline. The rustfactor lab's lasercraft-core is not the reference emitter; its original
> plans stay archived in superseded/.

> Decision 2 (non-laser tools: Score/Creaser, Draw/Pen, Punch, PrintThenCut/Print) = **2A**:
> skip with exactly one warning per skipped operation, never emit them as laser passes; a
> Cut in the same document still emits. Amend ROADMAP criterion 1 wording to "each laser
> operation's own ..." as the plan specifies.

## Decision

### Decision 1 — Ownership: 1A, StencilCraft

StencilCraft owns the Phase 3 output pipeline. The four surfaces that must agree
(desktop, CLI, MCP, and the document model) all live in StencilCraft; the `rustfactor` lab
has a CLI only, so OUT-03 (identical bytes from desktop, CLI and MCP) can only be proved
in StencilCraft. The lab's `lasercraft-core` is not the reference emitter; its three original
plans stay archived in `superseded/` and are not executed.

### Decision 2 — Non-laser tools: 2A, skip with one warning each

Operations whose tool has no G-code driver — Score (Creaser), Draw (Pen), Punch (Punch),
PrintThenCut (Print) — are skipped on export. Each skipped operation produces:

- one comment line in the G-code naming the operation and why it was skipped, and
- exactly one warning on every surface (desktop, CLI, MCP).

They are never emitted as laser passes. A Cut (or any other laser operation) in the same
document still emits normally. This resolves the old "Score as laser" research question:
Score is a creaser operation and is not burned as a laser line.

### Emission model

An operation is a **tool**, a **strategy** and **parameters**. The tool decides the machine
dialect and power mode; the strategy decides the strokes or runs. The kind → (process,
strategy) pairing is one-to-one for the nine non-Guide kinds, so the operation keeps storing
only its kind and the pair is derived. `OperationKind` is not extended (Phase 6 D-04).
Phase 6 adds Raster as a new `Strategy` in craft-libs on `Process::Laser`; the dispatch
stays an open registry, not a closed enum of strategies, so adding a strategy does not touch
the other strategies.

### Ownership table

| Piece | Owner | Plan | Cross-repo PR |
|-------|-------|------|---------------|
| Branch, git recipe, ADR stub | StencilCraft code worktree | 03-01 | none |
| Decisions (ownership, non-laser policy) and ADR | operator, recorded in StencilCraft ADR | 03-10 | none |
| Pure tool/strategy dispatch (std only, generic over tool and strategy ids) | StencilCraft `crates/dispatch`, portable to any repo | 03-02 | none |
| Laser tool, Line/Fill strategies, per-operation settings, `export_report` | StencilCraft `crates/gcode` | 03-05 | none |
| `Writer::set_passes` and GRBL acknowledgements | shared `craft-gcode` | 03-04 | superseded: the shared writer is used as pinned |
| Rev bump to the merged craft-libs revision | StencilCraft | 03-09 | superseded: no rev bump is part of this change |
| Profile definitions, dedupe, prefs migration | StencilCraft `apps/stencilcraft` | 03-03 | none |
| Profiles panel creator | StencilCraft `apps/stencilcraft` | 03-08 | none |
| Surfaces and parity | StencilCraft CLI, MCP, desktop | 03-06 | none |
| Round trip, hostile input, docs | StencilCraft | 03-07 | none |
| `rustfactor` lab crates (`lasercraft-core/cli/io`) | not touched under 1A | `superseded/` | n/a |

The operation and profile editors label 0% power and one pass as G-code export
defaults, not explicit overrides. The stored values and their legacy meaning remain unchanged.

### Tests that change under 2A

- One skip test per driverless tool: Score (Creaser), Draw (Pen), Punch, and
  PrintThenCut (Print). Each asserts the geometry is absent, exactly one warning is
  produced, and a Cut in the same document still emits.
- The characterization golden keeps exact output for Cut, KissCut, DieCut and Engrave.
  Perforate is intentionally skipped, with a warning, until it can output gaps.
- Surface parity tests (03-06) assert the skip warnings reach the desktop, CLI and MCP
  warning channels, with the same wording on each.
- `export_report` (03-05) returns the skip warnings alongside the G-code.

### Amended Phase 3 criteria

ROADMAP criterion 1 becomes:

> **1.** A job containing Cut, Engrave, and Score layers emits **each laser operation's own**
> power, feed, and pass count in the G-code.

The emphasis is the amendment: under 2A only laser operations emit, so the original
"each operation's own ..." would promise output for a Score layer that is now skipped with
a warning. Criterion 6 is unchanged and continues to guard the skip behaviour. The operator
updates `ROADMAP.md`; this plan does not edit the roadmap.

### Phase 6 — stored strategy override (accepted 2026-12-04)

Phase 6 adds Raster as a `Strategy` on `Process::Laser`. Because kind and
(process, strategy) are one-to-one for the nine non-Guide kinds, Engrave's default pair is
`(Laser, Fill)`; Raster cannot be a second kind without changing the kind model (Phase 6
D-04). The document therefore stores an optional `settings.strategy` override, accepted
only on Engrave and only for Fill or Raster:

- With no override, an operation's strategy is its kind's default (`Operation::effective_strategy`).
- An Engrave may store `strategy = Raster`; its Raster profile and export resolve the pair
  from the stored override, not from the kind alone.
- Switching strategy keeps the inactive block (`settings.fill` or `settings.raster`) so a
  switch back loses nothing; the exporter reads only the effective block.
- Profile definitions are keyed by (process, strategy), so (Laser, Fill) and (Laser,
  Raster) remain separate definitions sharing one registry.
- An operation holds shapes and images alike; the strategy decides what it burns. A Raster
  burns its image members as pictures and rasterizes its shape members into a bitmap
  first, and removing either object drops it from its operations in the same undo step.

A stored override that does not belong to the kind (for example Raster on a Cut) is
ignored and the kind's default pair applies.

## Consequences

- Power, feed and passes come from each operation's `OperationSettings` when set. Because
  `OperationSettings::default()` is power 0, speed 0, passes 1, a zero power, a zero speed
  and passes equal to 1 mean "not set"; the export defaults (`GcodeSettings.power`,
  `engrave_power` for Engrave, `feed_mm_per_min`, `passes`) apply as the fallback.
- Documents whose operations still carry default settings emit the same bytes as today
  (characterization test), and the CLI/MCP knobs keep working as defaults.
- An operation set to passes 1 cannot override an explicit CLI or MCP `--passes 3`; this is
  documented in `docs/mcp.md` and `docs/gaps.md`.
- Passes above `MAX_PASSES` are clamped and a warning is returned.
- Score, Draw, Punch and PrintThenCut export less than before: existing documents that
  relied on those kinds emitting laser moves now skip them, with one warning per operation
  on every surface. This is the deliberate behaviour change required by OUT-06.
- An explicit 0% power operation is not expressible; it would emit nothing useful anyway.
- Phase 6 builds sweep fill and raster on this separation in one place (StencilCraft).

## Alternatives considered

- **1B — lab owns the pipeline.** Rejected: desktop and MCP do not exist in the lab, so
  OUT-03 cannot be proved there, and a new cross-repo dependency would need an RFC
  (AGENTS rules 10, 26).
- **1C — dispatch and strategies in craft-libs, both apps consume them.** Rejected: the
  largest change; every strategy edit becomes a craft-libs PR plus a rev bump, and plan
  03-02 would be redone in craft-libs.
- **2B — keep emitting driverless kinds as laser passes.** Rejected: Score and the others
  would keep being burned as laser lines until each tool gets a driver, which is exactly
  the accident OUT-06 exists to prevent; OUT-06 would be proved by structure only.

## Verified git recipe (phase branch)

This worktree is a normal git worktree; the earlier cross-machine `--git-dir/--work-tree`
recipe does not apply here. Verified 2026-11-30 with `git status --short` and `git rev-parse --abbrev-ref HEAD` run
in the code worktree of this phase. Observed: the branch was `phase-03-tool-strategy-output`
and the working tree was clean. Local paths are left out on purpose: use `git -C <worktree>`
with your own worktree path for every commit on this phase.

Branch: **`phase-03-tool-strategy-output`** (cut from the operations-first branch tip;
already checked out in this worktree).

### Commit rule

Several plans edit this one working tree, so commits use **explicit pathspecs only**:

```
git -C <worktree> add <paths>
git -C <worktree> commit -m "<message>"
```

Never `git add -A`, `git add .` or `git commit -a`. Do not push or open a PR without the
operator (AGENTS rule 4).
