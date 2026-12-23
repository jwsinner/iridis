# 0842 — Not landed in C-22, and what O-02 can build on

**Status:** accepted
**Date:** 2026-12-23 · **Decided by:** implementing agent for C-22, under spec §13.0 · **Tickets:** C-22 · **Related:** ADRs 0830, 0837

## Not landed
- **Dialyzer on save.** On demand only, as the ticket says. A run costs seconds even with
  the PLT cached.
- **Credo's `--strict` toggle in the UI.** `.credo.exs` decides (its `strict:`), as on the
  command line; there is no IDE override.
- **Disable for more than one line**, or for the file. Only the one-line comment is offered.
- **Per-project persistence of the Problems filters.** They are quick filters for the
  window.
- **An IDE perf scenario for Credo on save.** The timings come from the gated tests and
  the app's own `lint:` log lines. `perf/*.toml` is lead-only.

## For O-02
- Problems entries carry `Problem.lint: Option<Arc<Issue>>` and `Issue::fixes` in N-01's
  `Fix` record. Ctrl+. can list them, and Apply Suggested Fix already applies the first.
- The details pane (ADR 0839) is where an Expert entry's explanation can go
  (`ide_mix::explain::explain`, computed on selection).
