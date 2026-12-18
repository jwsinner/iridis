# 0395 — Incremental tree refreshes ignore the helper's own reads of a supervisor

**Status:** accepted
**Date:** 2026-12-18 · **Decided by:** implementing agent for P-07, under spec §13.0 · **Tickets:** P-07 (amends ADR 0292's CHILDREN `if_unchanged`)

## Context
An incremental CHILDREN request carries the supervisor's stamp: its reductions after the
last full answer (ADR 0292). If the reductions are still equal, nothing ran, so nothing
changed, and the helper answers "unchanged" without calling the supervisor. Reading a
process's signal items (current function, dictionary, memory, links, monitors) costs the
target exactly one reduction (`settled_reductions/1` relies on that).

The GUI refreshes the tree and the process table together (ADR 0340). The PROCESSES answer
reads a row of every listed process, the supervisors included, so it moves every stamp.
Listing a parent also reads each supervisor child's dictionary (`is_supervisor/1`), which
moves that child's stamp too. The breakdown (ADR 0391) showed the result in
`runtime-otp-lab-10k`: the incremental tree answered **1 of 11** supervisors unchanged. It
listed the other 10 again, including `which_children` on the 10,000-child `WorkerSup`.
The tree's VM time was 1.0–5.7 ms (p50 1.85, p90 5.5, llvmpipe, 11 runs at load 13),
depending on how far the concurrent PROCESSES read had got, against 0.2–0.4 ms in the core
test, where nothing else reads. In the slow half it was the incremental refresh's long pole. The core gated test never saw this because it
refreshed the tree alone.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. The helper records, per supervisor, the run of reductions `{From, To}` that only its own reads moved it through: a read extends the run when the reductions before and after it differ by exactly one and the run ended where the read started; anything else ends the run. "Unchanged" = reductions equal the stamp, or the stamp lies in the run and the reductions are at its end** | Incremental tree back to "unchanged" for idle supervisors; cost per supervisor read: two signal-free `reductions` reads and one ETS write (supervisor rows only) | Self-contained in the helper; protocol unchanged; a gated test pins it | — | Must never call a change "unchanged" (below) |
| B. Run the process table only after the tree | No interference | Simple | — | The full refresh becomes tree + table in series (~16 ms instead of ~10) |
| C. Count our reads per PID and compare `reductions − reads` | Same gain | Simple | — | A read counted but not yet handled while the supervisor does one reduction of real work reads as "unchanged": wrong answers are possible |
| D. A different stamp (a digest of the children list) | — | Needs `which_children`, the cost the stamp exists to avoid | — | — |

## Decision
Option A, in `iridis_helper_ops`: `read_row/4` for PROCESSES rows that turn out to be a
supervisor's, `probed_is_supervisor/1` when a listed parent's children are checked, and
`only_probed/3` in the `if_unchanged` path. The runs live in the connection's ETS cache
(the one the incremental PROCESSES streams use) under `{probed, Pid}`, and they go when the
helper detaches.

Why it cannot report a change as "unchanged": a run is only extended by a read that saw
the reductions go up by exactly one across itself. A process_info call with signal items
returns after the target handled the signal, which costs one reduction. So in that window
the target did nothing else, and between two links of a run nothing else ran (the run must
end where the next read starts). Concurrent reads of the same supervisor see +2 and end
the run. A check that reads between a read's signal and its ETS update sees reductions past
the run's end, which counts as "changed". Each race costs a full answer, never a wrong one,
as ADR 0292 requires.

## Consequences
- `phase_e::e02_tree_detects_restarts_exits_and_new_children` now reads the process table
  twice, each time followed by a tree refresh, and asserts every supervisor answers
  unchanged. With the old helper it fails ("0 of 11 unchanged"). The supervised restart
  that follows in the same test still shows up as a change.
- The GUI's incremental tree: VM time p50 **0.74 ms**, p90 1.8 ms in 12 answers (22 runs,
  llvmpipe, load 11–20), from p50 1.85, p90 5.5 ms (`IRIDIS_PERF_DIAG`). The incremental
  refresh's pole is now the process table (VM p50 3.3 ms).
- `STATE` (`sys:get_state`) runs the target, so the run ends: the next tree refresh lists
  that supervisor once (as before).
- Run entries of supervisors that exited stay in the cache until detach. That is a few
  dozen bytes per supervisor read.
