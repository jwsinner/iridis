# 0867 — Not landed in O-02, and what to build next

**Status:** accepted
**Date:** 2026-12-23 · **Decided by:** implementing agent for O-02, under spec §13.0 · **Tickets:** O-02 · **Related:** ADRs 0850–0866

## Context
O-02's ticket lists more fixes and entry points than one pass could finish to the polish
bar. Each item below was left out on purpose, or found missing while testing. The
reason is given so the next ticket can pick it up.

## Not landed
- **KeyError for a missing LiveView assign.** KeyError offers the nearest key and lists the
  keys present, but nothing yet recognises `assigns` and offers "assign it in `mount/3`".
  The phoenix fixture has no LiveView error recording to test it against.
- **Protocol.UndefinedError for nil.** It offers `var || default` at the call (the
  default comes from the protocol: `[]` for Enumerable, `""` for String.Chars). It does not
  offer a guard or a `nil` clause in the function. That needs the enclosing function's
  heads, which `clause::heads` has, but the stub text was not settled.
- **Ecto cases are unit-tested only:**
  - NoResultsError → `get` with a nil branch;
  - a missing table → Run Pending Migrations;
  - connection refused → the reachability probe plus Show Repo Config.

  They are tested on recorded text, but not end to end against a database. The phoenix
  fixture runs without Postgres in tests, and no Docker database was started for O-02.
- **Colour-only marks in a terminal.** Blame printed with colours (ExUnit or IEx in the
  TERMINAL tab) loses its marks in `Emu::all_text`. The card then shows the clauses as
  "not compared" and asks the helper when an app runs (ADR 0857). Reading cell colours
  needs a coloured export from `ide-term`, which is hot.
- **The recompile banner covers C-10 sessions only.** An `iex -S mix` typed in the TERMINAL
  tab is not a C-10 session; a failed `recompile` there has no banner, but F4 finds it
  (ADR 0865).
- **Expert actions that are commands** (no edits, only `command`) are not shown: this
  client runs no server commands.
- **An inline popover at the line.** The card sits at the editor's top right (ADR 0862),
  not anchored to the suspect line.
- **F4 with Vim mode on** is bound (F4 is not a Vim key), but it was not exercised in a GUI
  test with Vim's interceptor active.
- **Accuracy beyond the corpus.** The 100 % in ADR 0864 is in-sample. The alpha's real
  errors should be added as cases, especially mis-indented code for the missing-`end`
  heuristic.
- **macOS and Windows runs.** `check-macos` and the Windows clippy build are run, but the
  GUI was only exercised on Linux (Xvfb). The check steps are in
  `docs/demo/README-macos.md` and `README-windows.md` for the founder.

## Consequences
None of these changes the data model. `Analysis`, `QuickFix`, `Offer` and the helper's
CLAUSE_MATCH have room for each: a new `Command`, a new rule in `runtime.rs`, or a coloured
text source.
