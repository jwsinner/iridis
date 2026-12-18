# 0391 — Instrumentation for the refresh span: worker and hand-off phases, VM answer times per thread, `IRIDIS_PERF_DIAG`

**Status:** accepted (the instrumentation); **proposed** (the `perf/e2e.toml` metrics below, for the lead to apply)
**Date:** 2026-12-18 · **Decided by:** implementing agent for P-07, under spec §13.0 · **Tickets:** P-07

## Context
The refresh span (ADR 0346) said how long a refresh took, not where the time went. To split
the tail into the worker's request and decode, the hand-off, the wait for the UI thread and
the apply (ticket P-07), the app had to record when each part happened, on one clock, in
the release build the harness drives. Frames had to be on the same clock, to tell a wait
for a frame from a wait for anything else.

## Decision
1. **Two trace phases**, `runtime.refresh.full.workers` (33) and
   `runtime.refresh.incremental.workers` (34). The driver's group marks one when the last
   part's worker finished, with the time it finished (`ide_perf::mark_at`, new; it records
   a given `Instant` rather than now). So `start → workers` is the worker's side and
   `workers → end` is the hand-off plus the apply. `end` and `.drawn` are unchanged.
2. **VM answer time per worker thread.** `ide_runtime::helper::take_reply_times()` returns
   and clears a thread-local `ReplyTimes { waited, decoded, replies }`, added to by
   `PendingReply::wait` / `wait_with_seq`: time blocked on the helper's answer, time
   decoding it, and the number of answers. A worker calls it at the start and the end of
   its job. A `Cell` in a `thread_local!`: no lock, no allocation (ide-runtime is a hot crate).
3. **One log line per part** (`log::info!`, and stderr under `IRIDIS_PERF_DIAG=1`):
   `"{span}: {part}: queued X, ran X, done X (VM X in N answers, decode X), UI got it X,
   applied X ms"`, all measured from the span's start.
4. **`IRIDIS_PERF_DIAG=1`** (`ide_ui::perf::diag`, read once) also prints, with a
   wall-clock stamp, every workspace `render`, a zero-size canvas painted last in the root
   element ("painted"), and git status and view hand-offs (ADR 0393). With GPUI's own
   `GPUI_MEASUREMENTS=1` ("frame duration: X") the frames line up with the parts. Off, it
   costs one load of a `OnceLock` per frame; the canvas is not built.

Alternatives considered:

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. Trace phases for the two sides of the span, per-part log lines, an env-gated stderr timeline** | Off: one `OnceLock` load per frame; the phases are one trace record each | The harness shows the split per run; the timeline answers "what was the UI thread doing" | — | stderr is noisy when on (opt-in) |
| B. A profiler (perf, Tracy) | — | Needs symbols and a different build; can't be read from the harness's numbers | — | Doesn't separate waits from work |
| C. Phases for every part (tree, procs, nodes × got/applied) | More trace records per refresh | Many more metrics for little gain: the log line has them | — | — |

## Proposed `perf/e2e.toml` change (protected path; for the lead)
Insert into scenario `runtime-otp-lab-10k`, before the `runtime.refresh.full.drawn`
metric. Informational metrics, no budgets: they show which side moved when a span misses.
Tested with a `--scenarios-file` copy.

```toml
[[scenario.metric]]
name = "runtime.refresh.full.worker"
from = "runtime.refresh.full.start"
to = "runtime.refresh.full.workers"
requires_toolchain = true

[[scenario.metric]]
name = "runtime.refresh.full.handoff"
from = "runtime.refresh.full.workers"
to = "runtime.refresh.full.end"
requires_toolchain = true

[[scenario.metric]]
name = "runtime.refresh.incremental.worker"
from = "runtime.refresh.incremental.start"
to = "runtime.refresh.incremental.workers"
requires_toolchain = true

[[scenario.metric]]
name = "runtime.refresh.incremental.handoff"
from = "runtime.refresh.incremental.workers"
to = "runtime.refresh.incremental.end"
requires_toolchain = true
```

## Consequences
- `docs/perf/p-07-refresh-tail.md` has the method and the commands.
- A binary built before this ADR has no `.workers` phases. With the change above the
  harness stops on such a binary ("trace has no `runtime.refresh.full.workers` event"), so A/B runs against an
  older build use the current `perf/e2e.toml` for it (as `docs/perf/p-07-refresh-tail.md`
  did).
