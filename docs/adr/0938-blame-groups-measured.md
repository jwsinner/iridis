# 0938 — Blame in every group: how it is measured, and what it costs while typing

**Status:** accepted
**Date:** 2026-12-23 · **Decided by:** implementing agent for hardening batch A, under spec §13.0 · **Tickets:** hardening A item 5 · **Related:** ADRs 0773 (cached group views), 0815 (blame and its budget), 0937 (blame in every group)

## Context
ADR 0937 paints the blame column in every group that shows a blamed file. The item asks
for "no added cost on the typing path", which has to be shown with numbers, not argued.
The editor's perf driver (`IRIDIS_PERF_EDIT`, `perf_edit.rs`) already types into a
generated file shown in several groups (`IRIDIS_PERF_EDIT_GROUPS=3same`: the same file in
three groups) and reports per-keystroke work, frames and the renders of inactive views.
It had no way to turn blame on, and running `git blame` inside the driver would time git,
not the editor.

## Decision
- **`IRIDIS_PERF_EDIT_BLAME=1`** makes the driver show a made-up blame of the typed-in file
  before typing starts (`Editors::perf_blame`): one commit per 40 lines, the same shape
  as a parsed `git blame`, no git run. The blame goes through the same `TabBlame` path as
  a real one, so the rows are spliced by `blame_follow_edits` on each keystroke and every
  group's column paints.
- **Two counters** prove that the columns really painted during the measured typing:
  `blame_paints` (columns painted) and `blame_views` (the distinct views they were in).
  They are kept in a thread-local that is only touched while the driver is active
  (`perf_edit::active()`), so a normal session pays one branch per column paint.
- The JSON gains `"blame": true|false` and, per file, `"blame_paints"` and `"blame_views"`.
  `perf/budgets.toml` is unchanged: the existing `edit.*` budgets apply.

## Measurement
Nine rotating triples (main, head, head with blame; the order rotates each triple so no
build always runs first). Release builds; software rendering (llvmpipe under Xvfb) in the
run image; `IRIDIS_PERF_EDIT_LINES=10000`, `IRIDIS_PERF_EDIT_GROUPS=3same`, a fresh copy of
`fixtures/library` per run. Main is 7a324a9 (code identical to ebc21fd, O-02 merged). Host
load (1-minute average) 3.5–16.6 during the runs; the host is shared.

| Build | median of per-run work p95 | range | median work p50 | median handled p95 | inactive renders | lost keystrokes | blame views |
|---|---|---|---|---|---|---|---|
| main | 6.73 ms | 3.66–7.94 | 3.94 ms | 1.26 ms | 406 | 0 | – |
| head, blame off | 6.09 ms | 4.99–7.55 | 3.89 ms | 1.22 ms | 408 | 0 | 0 |
| head, blame on (3 columns) | 5.82 ms | 3.86–7.68 | 3.40 ms | 1.10 ms | 404 | 0 | 3 (612–618 paints per run) |

All 27 runs typed the same text (the same final hash) with 0 view resyncs. The three builds
are within each other's noise: the spread inside one build (about 4 ms) is far larger than
any difference between the medians, and the blame-on runs are not slower. The column paints
only the visible rows of each view from rows the editor has already laid out (ADR 0937), so
the result is the expected one.

## Alternatives considered
| Option | Performance | Developer experience | UI polish |
|---|---|---|---|
| **Made-up blame through the real `TabBlame` path (chosen)** | measures only the editor and the column paint | one env var; deterministic | — |
| Run `git blame` on a committed fixture | adds git and process start to the run, and a temporary repo per run | closer to real use, but the git part is already budgeted (ADR 0815) | — |
| A new perf-e2e scenario with blame on | permanent coverage | `perf/e2e.toml` is lead-only; the existing edit scenario can take the env var later | — |
| No measurement (argue from the code) | — | cheapest | does not meet the item's "no added cost" bar |

## Consequences
- Anyone can rerun the comparison with `IRIDIS_PERF_EDIT_BLAME=1` and compare the
  `edit.*` numbers with and without it.
- The lead may add `IRIDIS_PERF_EDIT_BLAME = "1"` to a copy of the existing edit scenario
  in `perf/e2e.toml` to keep blame in mirrors covered. It is not required for this item.
