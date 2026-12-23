# 0792 — Stack frames: D-03's classification, one fold per run of non-project frames, first project frame is the link

**Status:** accepted
**Date:** 2026-12-23 · **Decided by:** implementing agent for O-01, under spec §13.0 · **Tickets:** O-01 · **Related:** ADR 0254 (D-03 frame classes), ADR 0413 (links)

## Context
Elixir traces mix project frames with dependency and Elixir/OTP frames. The ticket asks
for project frames shown and clickable, the rest folded to "+9 frames in deps and
Elixir", using D-03's classification, with the first project frame as the entry's link.

## Decision
- `frames::parse` reads `(app vsn) file:line: Mod.fun/arity` and the app-less forms;
  `Classifier` wraps `ide_exunit::FrameContext::frame` and caches the class per
  application. Unknown and dependency apps are *deps*; Elixir's and OTP's apps (and `.erl`
  files without an app) are *Elixir/OTP*; relative app-less paths are the project's.
- Consecutive non-project frames fold into one row with `fold_label` ("+9 frames in deps
  and Elixir", "+3 frames in Elixir", "+2 frames in deps"); a click opens that run.
- `Entry::first_project_frame` is the entry's link: drawn at the right of the head row and
  marked with an arrow in the trace. Links resolve through the terminal's resolver (C-06)
  so deps and toolchain files open read-only.
- The console and the RUN dock build the context from the run's directory: the project's
  application, `apps/*` of an umbrella, `deps/`.

## Alternatives considered
- **Fold everything after the first project frame.** Rejected: loses later project frames
  (a controller calling a context).
- **A second classification in ide-output.** Rejected: D-03 already decides; two would
  disagree.

## Why
Same classes as TEST RESULTS, so a frame reads the same everywhere.
