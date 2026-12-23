# 0830 — Credo and Dialyzer in Problems: what runs, when, and where the results go

**Status:** accepted
**Date:** 2026-12-23 · **Decided by:** implementing agent for C-22, under spec §13.0 · **Tickets:** C-22 · **Related:** ADRs 0170, 0242, 0255, 0694, 0696, 0831–0842

## Context
C-22 asks for Credo results (on save of changed files and on demand) and Dialyzer results
(on demand) in Problems, with:

- the check's name and an explanation from the check's own docs;
- quick filters by category and priority;
- "disable for this line" in the project's style;
- PLT progress and caching, and Dialyzer's "success typings are not proofs" note.

Both tools must respect trust (G9), go through the C-05 job runner without competing with
test runs, and be cancellable. Problems so far listed only Expert's diagnostics (ADR 0242).
O-02 (Go to Suspect, Ctrl+. quick fixes) comes later and must be able to attach fixes to
Problems entries.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| A. Credo and Dialyzer through Expert (or another language server) | no extra VM per run | Expert does not run Credo or Dialyzer; ElixirLS's Dialyzer is GPL-free but would be a second server | — | a second LSP process per project |
| B. Run the Mix tasks as user jobs in the C-05 queue, parse their machine output off the UI thread, and feed a producer-aware Problems store and the editor's diagnostics | one short VM per Credo run (≈ 0.5 s warm); Dialyzer only on demand | the same `mix credo` / `mix dialyzer` the user runs in a terminal, with their config | the same Problems panel, squiggles and popover as Expert's | Credo and Dialyxir output formats can change (parsers are tested on captured output of the pinned versions) |
| C. A long-lived Credo VM fed file contents | fastest repeated runs | a custom runner script that would have to track Credo's internals | — | an IDE-owned process inside the user's project; not how users run Credo |

## Decision
B.

- **Detection** (`ide_mix::lint::Linters::detect`): from the application model only. A tool
  is available when `credo` / `dialyxir` is a dependency of the root, the single app, or an
  umbrella child (then it runs in that child's directory). Nothing runs to find out.
- **Runs:** Credo on save (ADR 0834) and on demand; Dialyzer on demand only. Commands and
  arguments: ADRs 0832 and 0833. Through the job queue: ADR 0831.
- **Results:** Problems keeps one set per file and producer (ADR 0837). The editor shows
  them as squiggles and gutter marks next to Expert's (ADR 0838). The popover and the
  details pane show the check's own documentation (ADR 0835).
- **Commands:** Run Credo, Run Dialyzer, Cancel Credo and Dialyzer Runs, Toggle Credo on
  Save. Problems' toolbar has the same Run and Cancel buttons (ADR 0839).
- **Setting:** `credo.on_save`, on by default for projects that depend on Credo. A
  project that added Credo as a dependency asked for it; the run is cheap and off the UI
  thread.

## Consequences
- An untrusted folder has no `TrustedProject`, so nothing can be submitted (G9). The Run
  buttons are disabled with the reason, and saves are dropped rather than replayed.
- Nothing is added to the edit path. The save path gets one set insert and a timer.
