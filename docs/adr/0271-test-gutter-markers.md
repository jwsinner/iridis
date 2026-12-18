# 0271 — Test gutter markers: one icon per declared line, computed once per change

**Status:** accepted  
**Date:** 2026-12-18 · **Decided by:** implementing agent for the Phase D GUI, under spec §13.0 · **Tickets:** D-01 GUI ("gutter markers from per-file lines"), D-02 GUI ("gutter run buttons")

## Context
D-01 asks for gutter markers from the catalog's per-file lines; D-02 for gutter run buttons.
The editor already has a gutter provider for diagnostics (C-04, `DiagGutter` in
`editor/lsp_sync.rs`) that the editor asks for its visible rows every frame. A test file can
hold hundreds of tests, and results arrive in bursts of up to 1,024 events per frame
(ADR 0270), so the markers must not be recomputed per event or per visible row.

## Research
- The catalog stores each static node's line (`Location`), and its aggregation over
  modules/describes (`gutter::aggregate`, shared with the navigator) is one pass over the
  file's nodes.
- JetBrains IDEs and VS Code's test explorer show the same idea: a run icon on each test and
  group line, which turns into the latest result. Neither implementation was read or
  followed; only the visible behaviour.
- The diagnostic gutter already keeps its marks sorted by line and finds visible ones by
  binary search; tests can use the same lookup.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. One sorted mark list per open test file, rebuilt when the catalog's results or structure change (at most once per frame); the gutter provider merges it with diagnostics** | One pass per open test file per change; per frame a binary search over visible rows | Click the icon to run that test/describe/module; the command shows in the RUN dock | Same column and size as diagnostics; icon says never ran / pending / running / passed / failed / skipped | Diagnostic and test icons can share a line: the test icon wins (it is the run button), the diagnostic keeps its squiggle and hover |
| B. Compute marks per visible row on render | No storage | — | — | Catalog lock per row per frame; aggregation repeated |
| C. Separate gutter column for tests | — | Two places to look | Wider gutter in every test file | Layout churn |

## Decision
Option A. `exunit_ui::gutter::marks_for(catalog, aggregate, path, out)` fills `(row, Mark)` sorted by
row for each open test file (the aggregate is the navigator's pass, computed once); the workspace schedules `update_gutters` once per frame after a
`TestsEvent::Changed` (and on tab switch). A click on a mark resolves the node on that row
(`node_on_row`) and runs `Target::Node` — "Run test", "Run describe" or "Run module" — through
the same path as the palette, so trust, toolchain and save-first prompts apply. Untrusted:
the icons show the static tree (and results, if any), the click is disabled with the reason.

## Reasoning
1. **Performance.** Work is proportional to the open test files' node count once per change,
   never per event; drawing stays a binary search. Measured on a 5,000-test run (ADR 0270):
   the navigator's per-change pass (rows and the aggregation the gutter reuses) p95 ≤ 1.4 ms.
2. **Developer experience.** Running the test under the cursor's line is one click, and the
   result lands on the same line; the exact command is shown in the RUN dock as it starts.
3. **UI polish.** One column, one icon per line, colours shared with the navigator.

## Consequences
- Non-test files never compute marks; closing a test file drops its list.
- Generated tests (`for`, `doctest`) have no line of their own until a run reports them; their
  results show on the enclosing describe/module line through aggregation.

## How to overrule
Switch `marks_for` callers to option B (per-row lookups) or give tests their own column in
`editor/lsp_sync.rs`.
