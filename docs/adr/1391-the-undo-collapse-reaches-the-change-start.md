# 1391 — The undo collapse goes back to the change's start, past the times it met the text before

**Status:** accepted
**Date:** 2026-12-24 · **Decided by:** implementing agent for hardening batch AL, under spec §13.0 · **Tickets:** hardening AL (review of batch AH, finding 2) · **Related:** ADRs 1191, 1292, 1356

## Context
At a change's end the adapter undoes back to the text before the change and puts the result
back as one edit (the collapse). It stopped at the first undo that gave the text before, but
a change can pass through that text on the way (`ia<BS>b<BS>`): the steps before that
(`a`, Backspace) stayed in the editor's history, and `u` brought back text that was typed
and deleted. On main (`vim::tests::hal::u_after_a_change_never_brings_back_text_it_typed_and_deleted`,
26 of the case table's runs): `iz<Esc>ia<BS>b<BS><Esc>u` on `abc` gave `¦azabc` (the `a`
typed and deleted came back), and `R` typed and put back twice gave `¦Xabc`.

## Research
- `:help undo-blocks`: one change is one undo step.
- Vim 9.1 (tmux): after `iz<Esc>` then `ia<BS>b<BS><Esc>`, the first `u` is a visible
  no-op (the empty change) and the second gives `¦abc`; Iridis's first `u` gives `¦abc`
  (ADR 1356's known difference: one `u` fewer, no text lost).
- gpui-base's undo manager has no public step count and no call to drop a redo step; an edit
  that changes nothing records no step.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| A. Undo up to the change's step cap (counted high), then redo back to the deepest text equal to before | about 100 undos and redos per Esc for a long insert, each an editor event the language server sees | none in the engine | — | LSP churn on every Esc |
| **B. The engine counts the times the change came back to the text before (`passes`); the collapse undoes until it has met it that many times, then redoes back to the last it met** | per key, a compare of the span the change's edits covered (most keys: a length compare) | `ChangeTrack::check` and `note`; `Effect::Collapse` gains `passes` | — | native typing the editor coalesces can skip a pass: then the walk goes to the cap and redoes back to the deepest, as A |

## Decision
**B.** The compare covers only `lo..len-tail`, the span the change's edits touched (an IDE
edit during the change widens it); a span not on character boundaries falls back to a whole
compare.

## Consequences
- **Tests:** the test above (9 cases, and the undos the collapse made: one for `ixy<BS><BS><Esc>`
  typed natively (the editor joins the typing), two with engine typing, four for `xP` then
  `ia<BS>b<BS><Esc>`); the random-keys test types `ia<BS>b<BS><Esc>u` and
  `Rx<BS>y<BS><Esc>u`. The simulator's collapse mirrors the adapter's.
- **Known difference kept:** `<C-r>` right after a change that came to nothing can redo its
  first step: the steps are undone, not dropped (gpui-base has no call for it). Listed in
  `docs/alpha/vim-mode.md`; upstream issue worth filing (not filed).
