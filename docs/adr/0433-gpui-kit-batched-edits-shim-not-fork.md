# 0433 — gpui-kit has a batched edit but it is crate-private: keep the shim (one `replace` + region hint), recommend making it public upstream, no fork

**Status:** accepted
**Date:** 2026-12-18 · **Decided by:** implementing agent for P-08, under spec §13.0 · **Tickets:** P-08

## Context
P-08 asks that large multi-hunk edits (a whole-file reformat, a project replace in one
file) be applied as one batch. It also asks for research into gpui-kit's batched-edit
API, and a choice between a shim and an upstream recommendation, with no fork unless an
ADR shows it is needed. We pin gpui-kit `=1.0.0` (gpui-base 1.0.0).

## Research (gpui-base 1.0.0 source)
- `InputBaseState::replace_text_in_ranges(&[(Range<usize>, String)])`
  (`input/base/state.rs:5218`) is the batched edit we want. It is documented as "Apply a
  batch of edits as one atomic history transaction".
  - It sorts the edits and opens one undo transaction (`begin_transaction`, which is
    `pub(super)`).
  - It applies each edit to the rope and pushes one history entry per edit.
  - It hands the highlighter all the edits at once through
    `InputHighlighter::update_batch(&[(InputEdit, Rope)])`, so the highlighter can reparse
    once.
  - Undo replays the transaction in one pass ("multi-line batched replay",
    `replay_history`, `state.rs:3906`): annotations, folds and the wrap map are flushed
    once per monotonic run, and the highlighter and LSP run once.

  But the function is **`pub(crate)`**. Inside gpui-base it is used for indenting, Enter,
  multi-cursor paste and multi-cursor typing.
- Public edit entry points:
  - `replace` / `replace_text_in_range` (one range);
  - multi-cursor input (one text for all cursors);
  - `apply_lsp_edits` (`input/editor/lsp/mod.rs:164`), which loops
    `replace_text_in_range_silent` once per edit, so N undo steps and N highlighter
    updates.

  None of them applies different texts at different ranges as one step.
- So the IDE applies a reformat or a replace as **one `replace` of the span from the
  first change to the last** (ADR 0361, one undo step). It tells its own highlighter which
  regions changed with a `Split` hint, and remembers them for undo and redo (ADR 0432).
- **gpui-kit's own share** of the 10k-line reformat in the app (handler time minus our
  highlighter, `on_edits` and pause parts): **~3–5 ms**. That covers the rope edit, one
  history entry holding the span's old and new text, the wrap and display map over the
  span, search and change events. That share is the same with the hint or without it.
  The batched call would do per-edit work for 2,863 edits instead (a rope edit, a history
  entry and an `InputEdit` with a rope snapshot each). Whether that costs less than the
  span `replace` is not known without a fork. It is not measured here.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. Shim: one span `replace` + `Split` hint + recent-region ring (ADRs 0361, 0431, 0432); upstream: make `replace_text_in_ranges` public** | UI thread 4.5–10.9 ms for the reformat (gpui-kit ~3–5 of it) | ~150 lines in `syntax.rs`, tested | One undo step, cursors mapped (ADR 0361) | The hint relies on `replace` reaching the highlighter synchronously (it does, and the text check guards it) |
| B. `apply_lsp_edits` with the hunks | N reparses, N undo steps | Simple | Undo walks hunk by hunk | — |
| C. Fork gpui-base to expose `replace_text_in_ranges` | Unknown vs A (per-edit work × 2,863); undo regions for free | A fork of a pinned dependency to maintain | Same as A | The ticket forbids it unless necessary; it is not necessary, since A meets the budget |

## Decision
Option A. Nothing in this ticket needs a fork. The UI-thread cost that remains in
gpui-kit (~3–5 ms) is under a frame.

**Upstream recommendation** (gpui-kit / gpui-base issue, text ready to file):
> Make `InputBaseState::replace_text_in_ranges` public (or add
> `EditorState::replace_ranges(&[(Range<usize>, impl AsRef<str>)])` that calls it). It
> already does what editors need for formatter results, project-wide replace and LSP
> `WorkspaceEdit`s: one undo step, one `update_batch` for the highlighter, a batched
> replay on undo. `apply_lsp_edits` could use it too; it currently makes one undo step
> per edit. For very large batches (thousands of edits), one history entry per batch
> instead of one per edit would keep undo memory and replay time proportional to the
> change.

## Consequences
- If upstream exposes it, the IDE can switch the reformat and the replace to it. The
  highlighter's `update_batch` would get the regions directly, including on undo, and
  `Split`, the hint and the ring (ADR 0432) could go. Measure first: the batched call
  does per-edit work.
- Until then, `Editors::apply_reformat` and `Editors::apply_file_plan` set the hint, and
  `syntax.rs` keeps the ring.

## How to overrule
Fork gpui-base and make the function `pub`. Call it from `apply_reformat` and
`apply_file_plan`, and implement `update_batch` in `editor/syntax.rs` as one
`edit_disjoint_detached`.
