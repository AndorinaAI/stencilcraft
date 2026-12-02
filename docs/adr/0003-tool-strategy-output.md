# ADR 0003: Tool/strategy output ownership and non-laser policy

- **Status:** pending operator decision (plan 03-10)
- **Date:** 2026-11-30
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

The answers are recorded here by plan 03-10, not by the plans that create the groundwork.
Plans 03-04, 03-05, 03-06 and 03-09 read this file first and stop unless the answers are
recorded here (no reply is not consent).

## Decision

_Pending operator decision (plan 03-10). To be completed once the operator answers the two
questions above._

## Verified git recipe (phase branch)

This worktree is a normal git worktree; the earlier cross-machine `--git-dir/--work-tree`
recipe does not apply here. Verified 2026-11-30 with:

```
git -C /home/r2d2/Sandbox/lasercraft/worktrees/stencilcraft-gcode status --short
git -C /home/r2d2/Sandbox/lasercraft/worktrees/stencilcraft-gcode rev-parse --abbrev-ref HEAD
```

Observed output:

- `rev-parse --abbrev-ref HEAD` → `phase-03-tool-strategy-output`
- `status --short` → (empty; clean working tree)
- `rev-parse HEAD` → `86d44ebea2de8c90d22616ebd1322cdbee840594`
- git dir in use → `/home/r2d2/Sandbox/lasercraft/refs/stencilcraft/.git/worktrees/stencilcraft-gcode`
- work tree → `/home/r2d2/Sandbox/lasercraft/worktrees/stencilcraft-gcode`

Command prefix for every commit on this phase:

```
git -C /home/r2d2/Sandbox/lasercraft/worktrees/stencilcraft-gcode ...
```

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

## Consequences

_Pending. To be filled in with the decision in plan 03-10._
