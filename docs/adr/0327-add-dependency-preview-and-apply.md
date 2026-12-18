# 0327 — Adding a dependency: the package view's form, a whole-file diff preview, one-edit apply when trusted, and the C-13 hook

**Status:** accepted  
**Date:** 2026-12-18 · **Decided by:** implementing agent for the Phase C GUI, under spec §13.0 · **Tickets:** C-11/C-12 GUI (checklist steps 5–8); boundary with C-13

## Context
W12 steps 3–7: package detail, choose release/requirement/scope/target, preview the
`mix.exs` edit, confirm. `plan_add` (ADR 0232) returns `Edit(EditPlan)`, `Declared` or
`CopyOnly`; plans carry the hash of the text they were made from. Spec §9.2: adding a
dependency is trusted only. Fetching (`mix deps.get`, rollback) is C-13, another lane.

## Research
- `Preview { first_line, before, after }` covers only the changed lines; a diff of the whole
  old and new text through ide-git's `FileDiff` gives correct line numbers and context and
  reuses the `Diff` element (ADR 0321).
- The open document may have unsaved edits; the plan must be made against the buffer and
  re-checked at apply time (`plan.check`), as project replace does (ADR 0162: one
  selection replace = one undo step).
- C-13's `DepTransaction::begin(model, mix_exs)` must snapshot before anything is written.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. Package view in the editor area; planning and the preview diff on the background executor (open buffer text or the file, BOM excluded); apply = one selection replace spanning the edits in the open editor (undo once), else `apply_to_disk`; untrusted Confirm reads "Trust this folder to add dependencies" and opens the trust flow** | Off-thread; small texts | The planner stays the only writer of tuples | Real line numbers; Declared/CopyOnly explained with Go to links | — |
| B. Preview from `before`/`after` only | Less text | Line numbers need offsetting | Less context | — |
| C. Write to disk even when open | — | — | Buffer and disk diverge | Conflict banner |

## Decision
Option A. Defaults: release `default_release(include_pre)`, requirement
`default_requirement`, Exact `== x.y.z`, live `Requirement::parse` errors, `only:` dev/test
plus the probe's environments, Runtime unticked → `runtime: false`, `AddRequest.app` from
`hex.release(..).meta.app` when it differs, target from `planner::targets` with notes and
`default_target` preselected. `Conflict::Changed` asks for a new preview. After a
successful apply, `Workspace::dependency_added` reports it; **this is the C-13 hook**
(`DepTransaction::begin` goes before the write in `hex_apply`; `edited`/`fetch` after it in
`dependency_added`). Until then the user runs "Mix: Get Dependencies".

## Reasoning
1. **Performance.** Nothing on the UI thread beyond building the view.
2. **Developer experience.** Clear seam for C-13; plans never applied to other text.
3. **UI polish.** One undo reverts the add. Either way `mix.exs` then opens at the new
   element's line.

## Consequences
- An open `mix.exs` is left unsaved after the add (the user saves; C-13 will decide whether
  to save before fetching).

## How to overrule
Write to disk always (C), or preview `before`/`after` only (B).
