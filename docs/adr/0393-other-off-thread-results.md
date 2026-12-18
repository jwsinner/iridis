# 0393 — Other results applied from a worker: git status gets one redraw per update; the workspace index and test results stay as they are

**Status:** accepted
**Date:** 2026-12-18 · **Decided by:** implementing agent for P-07, under spec §13.0 · **Tickets:** P-07

## Context
P-07's scope includes "the same treatment for any other off-thread result applied the same
way (git status, the workspace index, test results) if the breakdown shows the same
cause". The cause found for the runtime refresh (ADR 0390) was a redraw we requested right
before a result we were waiting for, so the result waited for that frame's raster and
present. Each of the three paths was read for that pattern and for a UI-thread apply
larger than a pointer swap.

## Findings

| Path | How the result reaches the UI | Same pattern? |
|---|---|---|
| Git status (ADRs 0220, 0263, 0320) | Status from the git service → `git_updates` stored it **and updated the status bar** (branch, count: a redraw), then spawned the badges and rows build; that result came back to `git_view_built`, which applied the badges, rows and panel | Yes, in shape: two redraws for one update, the first requested before the second result |
| Workspace index (ADR 0351) | The worker publishes an `Arc<Published>`; `index_published` swaps the handle and drops the old index on the background executor | No: one pointer swap, no redraw of its own before it |
| Test results (D-01–D-04 GUI) | Drivers write into a shared model under its lock and wake the UI with a bounded(1) channel; `pull` reads version numbers and notifies the views that changed | No: no second step, nothing requested before the wake |

Measured for git with `IRIDIS_PERF_DIAG=1` (ADR 0391), `ttw-library-git` (the `library`
fixture with two modified files, cold), 2 interleaved rounds of 10 runs plus a warm-up per
binary, llvmpipe, load average 24–47 from other lanes:

| | statuses | frames started between "status applied" and the view applied | status → view applied p50 / p95 / max | view's wait for the UI thread p50 / max |
|---|---:|---:|---|---|
| before (main + diagnostics) | 48 | 0 | 0.10–0.20 / 0.50–1.0 / 1.7 ms | 0.01–0.02 / 1.2 ms |
| after | 48 | 1 (another view's frame, during startup) | 0.10–0.40 / 0.30–3.0 / 27.4 ms | 0.01–0.04 / 2.6 ms |

On this fixture the view builds in 0.03–1.0 ms. That is far less than the gap to the next
frame (GPUI paces frames at the display's refresh; under Xvfb every 48 ms, ADR 0392), so
the status bar's redraw and the view's apply landed in the same frame both before and
after. The one frame in the after rounds was drawn for another view at startup. It is the
same case as the frames of other views in ADR 0392. `ttw.s1.git` p50 was 117.7 / 148.3 ms
before and 227.5 / 101.5 ms after, at load 25–47. That is the load from other lanes, not a
change: these rounds cannot resolve a difference.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. The status bar's branch and count are set in `git_view_built`, with the badges and rows, from the same `GitStatus`** | One redraw per update. No frame of ours can start between the two steps when the view's build is slow (large repositories, many changes) | The status bar, the tree badges and the GIT panel always show the same status | The count shows ≤ 1 ms later on `library` | — |
| B. Leave it | No measured cost on `library` | — | The status bar can show a newer count than the panel for one build | A slow build waits for the status bar's frame, as the runtime refresh did |
| C. Change the index or test-result paths too | Nothing to gain: neither has the pattern | — | — | — |

## Decision
Option A for git. The workspace index and test results are left as they are.

## Consequences
- Every off-thread result in the IDE now reaches the UI with one redraw, after its apply.
- A diag line for each git hand-off (`git: status N applied`, `git: view of status N built
  in X ms, UI got it Y ms later`) is kept under `IRIDIS_PERF_DIAG`.
