# 0804 — Where readable output applies: console, RUN dock, generators and New Project, test logs

**Status:** accepted
**Date:** 2026-12-23 · **Decided by:** implementing agent for O-01, under spec §13.0 · **Tickets:** O-01 · **Related:** ADR 0342, C-05, C-16, C-17, D-03

## Context
The ticket names the runtime console, the job output pane (lifting C-17's 32-line limit)
and test logs; the terminal gets links only.

## Decision
- **CONSOLE (pipe runs):** a `ReadableView` replaces the line list; Readable is the
  default and **Raw** shows the `LogBuf` exactly as before (same rows, same links, the
  dropped-lines line). IEx runs keep their terminal.
- **RUN dock:** the selected test run's or Mix job's output is a `ReadableView` fed by
  version; Raw shows the model's lines.
- **Generators and New Project:** their output boxes show every line as readable output in
  a scrollable box (Generators: 18 rem while running and on failure, the whole Output tab
  when ready; New Project: 20 rem). The last-14 and last-32-lines limits are gone.
- **TEST RESULTS:** the captured log and the console output of a failure have "Open as
  Readable Output", which opens them in the editor area.
- Toolbar on every surface: Readable | Raw, search, Filter (level, Errors Only, Show Only
  New, application), counts, Pause, Follow, Copy raw. Palette commands: Output: Readable
  or Raw, Errors Only, Show Only New, Filter by Level, Pause or Resume, Follow, Search
  (they act on the editor-area view if shown, else the console's).
- N-01 explanations: an error N-01 knows gets an "In plain words: …" row; clicking it opens
  a card with `popover_markdown` — the problem popover's format.

## Alternatives considered
- **Readable as an opt-in.** Rejected: the ticket's point is that the default is readable;
  Raw is one click.
- **Inline expansion of the explanation as rows.** Rejected: Markdown with code blocks does
  not fit uniform rows; a card keeps the list uniform.

## Why
One component everywhere, so users learn it once; Raw keeps the old console exactly.
