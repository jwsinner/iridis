# 0950 — The journey probe shows the alpha features' views: groups, blame, Problems, the suspect card, readable output, the graph, CHANGES, the Phoenix view

**Status:** accepted
**Date:** 2026-12-23 · **Decided by:** implementing agent for hardening batch B, under spec §13.0 · **Tickets:** F-03a, V-01, B-08, E-06, O-01, C-09b, C-22, C-23, O-02 · **Related:** ADRs 0620, 0622, 0951

## Context
F-03a's probe (ADR 0620) shows trust, tabs, focus, tests, the run, processes and notices.
The features landed since F-03a draw things the probe could not see:
- editor groups and their tabs;
- the blame gutter;
- Problems from Credo, Dialyzer and Phoenix;
- the suspect card and its fix preview;
- the console's readable model;
- the supervision graph;
- CHANGES;
- the Phoenix view;
- Vim's command line;
- the keys sheet and confirmation dialogs.

Most of them paint on a canvas, or in rows the driver cannot address. A journey must
check what the user sees, not the code that drew it.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. Each view adds a `journey_json()` beside its model; the probe's snapshot includes them** | built only with `IRIDIS_JOURNEY_STATE` set (off by default); lists capped (64 problems, 120 readable rows, 16 blame summaries, 24 lit graph nodes) | one function per view, next to the fields it reads; batch A's files (`split.rs`, `blame.rs`, the graph's rendering) are only read, from child modules (`editor/journey.rs`, `runtime_ui/graph/journey.rs`) | — | the probe shows the model, so a paint bug that leaves the model right is not caught (screenshots stay for that) |
| B. `.test_support()` on every row and chip, read through the driver | element tree per query | many small edits in other tickets' views | — | the canvases (graph, gutter) have no elements to find |
| C. OCR the failure screenshots | seconds per check | brittle | — | — |

## Decision
A. New fields in the snapshot:
- `groups`: groups in reading order, with tabs, pins, focus and whether the active views mirror one buffer;
- `blame`: shown, committed and uncommitted lines, summaries;
- `problems`: items with producer, check and line; counts by producer; each tool's state;
- `suspect` and `recompile_banner`;
- `console_readable`, `console_raw` and `run_dock`: entries, rows, folded rows, kinds, paused, and the last 120 rows' text;
- `view`: the aux view's own model (readable, Phoenix, fix preview, runtime graph);
- `changes`: branch, staged, unstaged, message, amend, outcome;
- `shown`: the last keys sheet and confirmation;
- `status.vim_cmdline`, `status.vim_showcmd` and `active.cursor_col`.

`journey::shown(kind, text)` records what a dialog showed, with the probe on only.

## Consequences
- The nine journeys of ADR 0951 check these fields. The redaction check (ADR 0954) reads
  the same texts.
- With the probe off, nothing new runs. With it on, the snapshot costs a little more (it
  scans at most 4,000 readable entries and 4,000 blame rows).

## How to overrule
Drop the fields from `Workspace::journey_snapshot`. The `journey_json` functions are then
unused.
