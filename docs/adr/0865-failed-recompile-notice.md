# 0865 — The failed-recompile notice: where, how sure, Jump and Fix; the app keeps its old code

**Status:** accepted
**Date:** 2026-12-23 · **Decided by:** implementing agent for O-02, under spec §13.0 · **Tickets:** O-02, C-10 · **Related:** ADRs 0850, 0854, 0861, 0863

## Context
When C-10's recompile fails, the running app keeps its old code. The ticket wants a
notice that says so, with the location ("Recompile failed: lib/shop/cart.ex:42, missing
`end` (likely after line 37)") and Jump and Fix buttons.

## Decision
- **Trigger.** `iterate_refresh` already sees a Runtime session's level change. When it
  becomes Error, `suspect_recompile_failed(true)` runs; when it becomes Ok, the notice is
  cleared.
  - After 300 ms (`RECOMPILE_SETTLE`, so the error's last lines have arrived), the analysis
    runs on a worker.
  - For an IEx run it reads the terminal's last 600 lines; otherwise it reads the
    console's output model. In both cases it uses the last compile error.
  - It costs one analysis per failed recompile (a few ms, off the UI thread), never per
    edit or per keystroke.
- **The text** is built by `notice_of`:
  - "Recompile failed: `<the reported file:line>`, `<the error's words>`". The words come
    from the block's `error:` line, and `missing terminator: end` is shortened to "missing
    `end`".
  - When the suspect is not the reported line, it adds "(likely after line N)" for a
    missing `end`, "(likely line N)" otherwise, or "(at line N)" when certain.
  - A second line says "The app keeps running its old code until a compile succeeds."
- **Placement:** a danger banner between the console's header and its body. The buttons
  are **Go to Suspect** (opens the line and the card) and **Fix…** (primary, with the
  first edit fix's title as tooltip). Fix opens that fix's preview (ADR 0863); it never
  applies directly.
- **Untrusted folders:** C-10 cannot run there, so the notice never shows.

## Alternatives considered
- **A toast.** Rejected: it disappears, while the state it reports (old code running)
  lasts until the next good compile.
- **Analysing lazily on Go to Suspect only.** The notice's text needs the suspect line, and
  the analysis is cheap and runs once per failure, so it is computed eagerly here. Go to
  Suspect then reuses the stored result.

## Consequences
- The TERMINAL tab's own `iex -S mix` sessions are not C-10 sessions. A failed `recompile`
  typed there gets no banner, but F4 still finds the error (from the terminal's text).
- The banner is cleared only by a successful recompile or a new run.
