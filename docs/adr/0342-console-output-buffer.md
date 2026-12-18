# 0342 — The CONSOLE tab: the app's output in a capped line buffer, read by threads, drawn virtualized

**Status:** accepted  
**Date:** 2026-12-18 · **Decided by:** implementing agent for the Phase E GUI, under spec §13.0 · **Tickets:** E-01 GUI (stderr/PTY chunks fed to `note_output`; where the output goes)

## Context
A Run or Run Plain starts `mix run --no-halt` or `mix phx.server` with pipes. Its output
has to go somewhere, and it may be large: Phoenix logs, or a crash loop. The helper's
diagnostics (`[iridis-helper] …`) arrive on the same stderr or PTY and must reach
`RuntimeRun::note_output` while the run is starting, so the UI can say why a run is
uninstrumented. The RUN dock (ADR 0272) is about tests and Mix jobs and has its own
model.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. A new bottom tab CONSOLE. Two reader threads (stdout, stderr) append to one `LogBuf`: ANSI and OSC sequences stripped across chunk borders, CR rewrites the open line, tabs expanded, 4 MiB cap (the oldest half is dropped, counted). A bounded(1) channel wakes the view; a `uniform_list` draws the visible lines; it follows the end unless scrolled up** | Appends are amortised O(bytes); the UI lays out ~40 lines per frame; 64 KiB at most of helper diagnostics is kept for `note_output` and only while starting | Self-contained; unit-tested without a VM | One place for the app's output and IEx | ANSI colours of pipe output are dropped (the terminal keeps them for IEx) |
| B. Reuse the RUN dock | — | Mix-job model and the app run are different lifecycles | A long-running server would push test runs away | Coupling with D-GUI's dock |
| C. A text editor buffer | Rope edits per chunk | Read-only buffer plumbing | Search for free | Heavy for a log; highlighting cost |

## Decision
Option A (`runtime_ui/log.rs`, `runtime_ui/console.rs`). The CONSOLE tab shows a dot while
a run is alive, opens when a run starts, and keeps the last run's output after it ends.
Its header has the command, the state, and Runtime, Detach and Stop buttons. Pipe output
loses its colours. The IEx terminal (ADR 0341) keeps them. The helper's diagnostic feed
stops when the run leaves `Starting`.

## Consequences
- Output is never written to disk or to the IDE's log. Only the line "started `…` in …
  (run …, root pid …)" is logged.
- The app's own output may contain secrets (for example, a logged config). It is kept in
  memory only, and only for this run.
