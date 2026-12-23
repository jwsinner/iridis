# 0850 — Actionable errors: a pure crate, evidence-only labels, analysed when asked

**Status:** accepted. Lead note (2026-12-23, O-02 merge): merged after DBG-06, which also added a helper module. `BEAMS` in `ide-runtime` ships 22 beams, and the beams were rebuilt from the merged sources. The 16-of-16 accuracy on likely suspects is in-sample, so add the cases alpha testers hit to the corpus.
**Date:** 2026-12-23 · **Decided by:** implementing agent for O-02, under spec §13.0 · **Tickets:** O-02 · **Related:** ADRs 0694, 0696, 0807, 0851–0867

## Context
O-02 asks for Go to Suspect (from an output entry, a crash card, a failed-recompile notice,
a test failure or a Problems row) and quick fixes, every one labelled **certain** (the
compiler or runtime said so) or **likely** (a heuristic, which says why). There is no AI.
Fixes are previewed and applied as one undo step, never automatically. Nothing may run
on the edit path, and `edit.input` must not regress.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| A. Analysis inside `ide-output`'s recogniser: every entry gets a suspect and fixes as it arrives | work per entry on the feed thread, mostly wasted | always ready | instant | reshapes O-01's entries (ADR 0807 rejected it) |
| B. A new pure crate `ide-suspect` (no GPUI), called on a worker when the user asks, with a `Sources` trait for files, the index and `mix.exs` | nothing until asked; one analysis is 0.1–12 ms | testable on recorded output, headless | the card shows after a worker hop | none found |
| C. Ask Expert for everything (code actions only) | a request per ask | Expert has no runtime errors and few quick fixes | — | depends on Expert's coverage |

## Decision
B, with Expert's code actions added to Ctrl+. (ADR 0860).

- `ide-suspect` depends on `ide-mix` (N-01's records, `Topic`, `Fix`) and `ide-output`
  (O-01's `Entry`). Its `Analysis` holds the suspect (`Place` + `Label` + what is
  there), fixes (`QuickFix`: edits against the text `Sources` gave, a command, or a
  place), notes, the clause comparison, a match's value against its pattern, and what to
  ask the helper.
- **Labels.** `Certain` only when the tool's own words or data say it: the compiler's
  location and hints, the runtime's stack frame and value, Elixir's blame, the helper's
  matcher. Everything found from structure (indentation, block pairs, a tail call's
  hidden caller, a table of Hex packages) is `Likely` and its `why` names the rule.
- **Fixes carry `expect`**, the exact text they replace. The UI drops a fix whose file
  no longer has that text, so a stale fix cannot be previewed.
- **Lazy.** The UI copies the entry and its text under the readable model's lock (or the
  buffer, or the terminal's last 600 lines) and analyses on a worker
  (`suspect/workspace_glue.rs`). The only automatic analysis is one per failed
  recompile (ADR 0865). Diagnostics, output and edits never trigger one.
- **Side tables, not entry fields** (ADR 0807): nothing in `Entry` changed.

## Consequences
- The crate is tested on real recordings (ADR 0864) without a window.
- A new error shape is one function in `compiler.rs` or `runtime.rs` plus a corpus case.
