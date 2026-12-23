# 0852 — What the analysis reads, and one offer type for every fix

**Status:** accepted
**Date:** 2026-12-23 · **Decided by:** implementing agent for O-02, under spec §13.0 · **Tickets:** O-02 · **Related:** ADRs 0850, 0860, 0863

## Context
A fix is an edit against a file's text. The text must be what the user sees (an unsaved
buffer when there is one), and the fix must still apply when it is taken. Fixes come from
four places: `ide-suspect`, N-01's one-line `Fix` records, Credo's and Dialyzer's fixes
(C-22), and Expert's code actions.

## Decision
- **`UiSources`** (ide-ui) implements `ide_suspect::Sources`: the editors' unsaved
  texts first, then the disk (cached per analysis); a printed path is resolved as given,
  under the project, or under an umbrella's `apps/*`. `modules_named`/`module_file`
  come from the published workspace index (no parse); `deps` from `mix.exs`'s `deps`
  function, read as text, and whether `deps/<name>` exists.
- **`Offer`** is every fix as the UI shows it: title, origin (`compiler`, `runtime`,
  `Iridis`, `N-01`, `Credo`, `Expert`, …), label (`None` for another tool's fix, which
  claims nothing), quick fix or refactoring, action (edits per file against a `before`
  text, a command, or a place) and why it is disabled.
- `offer_of` turns an `ide-suspect` fix into an offer only if every edit's `expect` is
  still the text at its range. Offers with the same edits are merged, keeping the first
  (the compiler's "Rename to `_x`" and Expert's are one row).
- Commands that run Mix (`deps.get`, `ecto.migrate`) are disabled outside a trusted
  folder with "Trust this folder to run Mix tasks" (G9). Edits and explanations show
  in any folder.
