# 0310 — Warm-on-open jobs make way for user jobs: overtake when queued; requeue (Linux) or promote when running

**Status:** accepted (implementing agent; lead reviews)  
**Date:** 2026-12-18 · **Decided by:** implementing agent for C-08/C-13, under spec §13.0 · **Tickets:** C-08 (T5; uses C-05)

## Context
T5: no IDE-initiated compiles except opt-in warm-on-open; "user-triggered compiles and tests
take priority". C-08: warm-on-open runs at reduced priority through the C-05 queue so it
yields to user-started jobs and never races a user build. The C-05 queue is FIFO per build
root: a warm compile submitted at open would make the user's first compile wait behind it,
running at nice 10 the whole time. Two cases need a rule: a warm job still *queued* when a
user job arrives, and a warm job already *running* on the user job's build root. On Linux
without `CAP_SYS_NICE` (this machine; most desktops) a lowered process can't be raised
again (ADR 0171).

## Research
All on this machine (i7-11850H, 16 threads, Linux 6.8, `RLIMIT_NICE` 0), Elixir 1.20.5 /
OTP 29.2, the committed `phoenix` fixture with its deps fetched (cold dev compile 8.0–8.5 s,
43.7 CPU-s). Shared with other agents (load average 5–32); see
`docs/perf/c-08-c-13.md` for every run.

- **What a killed compile keeps.** `mix compile`, SIGTERM to its group at *k* s, then a
  second `mix compile`: k = 2 → 8.0 s (nothing kept), k = 4 → 7.05 s, k = 6 → 4.38 s (full:
  8.0 s). Mix keeps every dependency it finished; the ones in progress (Elixir compiles
  several at once) start again. So stopping a warm compile wastes the in-progress work,
  up to everything early on.
- **Stop latency.** A requeued warm compile hands over the build root in 45 ms on an idle
  machine (gated test `a_user_compile_arriving_mid_warm_up_gets_the_build_root`) and
  0.09–0.36 s at load 19–30 (the example's `queue_wait`): SIGTERM, the BEAM's
  `init:stop`, the job thread's requeue.
- **Mix's lock never fired.** In every run `mix_lock_wait` stayed 0: the queue serializes
  first, so the user job never waited on a half-stopped warm compile's build lock.
- **Requeue vs wait, user clicks during the warm compile** (median of 5, no Expert):
  click at 3 s → wait 6.46 s (requeue) vs 5.94 s (wait); at 6 s → 3.07 s vs 3.13 s. At low
  load the two are within noise; waiting keeps the in-progress work, requeueing gets the
  user's job normal priority.
- **Under contention the lowered job is starved.** With an Expert stand-in (a compile into
  its own build path at nice 10, as Expert's engine does at open) the warm compile and Expert
  share the CPU equally, while a user job at nice 0 gets ≈ 90 % of it (CFS weights 1024 vs
  110). With other nice-0 load (the other agents here, a browser) a nice-10 job gets ≈ 10 %:
  a remaining 4 CPU-s of warm compile then takes tens of seconds, while the user's own job
  would run at full share. Model: requeue is faster iff the lost work *L* < (*s_u*/*s_w* − 1)
  × remaining work, with *s_u*, *s_w* the shares of a nice-0 and a nice-10 job: never when
  idle, early in the compile when Expert competes, almost always under nice-0 load.
- **Promote where possible.** macOS and Windows restore priority without privilege (ADR
  0171); there the warm job can simply become normal priority and keep every bit of work.

## Alternatives

### D1. A warm job still queued

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. A user job is inserted before the first queued warm job on its build root** | The user never waits for a warm job that has not started | One rule in `enqueue` | Warm rows move down, announced as `Queued` | — |
| B. FIFO | User waits for a whole lowered compile | — | "Queued behind warm-up" | Violates T5's priority |

### D2. A warm compile running on the user job's build root

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. `WarmYield::auto()`: promote (restore normal priority, count as user work so Expert yields) where `priority_restorable()`; otherwise requeue (stop, user job first, warm job queued again behind it)** | Zero waste where the OS allows; on Linux the user's job always runs at normal priority and the worst case is bounded by one cold compile + ≈0.1–0.4 s | One enum, settable per queue (`set_warm_yield`) for measurements | `JobEvent::Yielded { requeued }`: "paused for your build" / "continues at normal priority" | Early on Linux a requeue may redo up to the whole in-progress work |
| B. Wait (keep it running lowered) | Best when idle; starved under nice-0 load, unbounded | Simplest | "Queued behind warm-up" | The user's build effectively runs at background priority (T5) |
| C. Requeue everywhere | Wastes work where promotion was free | — | — | — |
| D. Cancel the warm job for good | Same waste, and test env etc. never warmed | — | — | — |

### D3. User jobs that don't compile, and warm `deps.get`

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. A user job that does not compile (`deps.get`, `clean`, `deps.update`) always requeues a running warm compile (its work may be invalidated and is not what the user waits for); a running warm `deps.get` is never stopped (the user's job needs the deps too), only promoted where possible** | No compile racing a dependency change; no half-fetched deps | Kind-based, in `make_way_locked` | — | — |
| B. Same rule for every pair | A user compile would kill the `deps.get` it depends on, then fail with "run mix deps.get" | — | — | — |

## Decision
D1 A, D2 A, D3 A. `JobQueue::warm_yield`/`set_warm_yield`, `WarmYield::{Promote, Requeue,
Wait}`; `Record::yields`, `Record::promoted`, `Counters::warm_yields`,
`JobEvent::Yielded`. A requeued job keeps its id, first start time and output; both runs
are known to the queue, so `scan_audit` does not count them.

## Reasoning
1. **Performance.** The user's job gets the build root at once and runs at normal priority
   on every OS; where the OS allows it nothing is thrown away. The cost of the Linux choice
   is bounded (≤ the in-progress work, measured ≤ 8 s on a cold `phoenix`), while waiting is
   unbounded under contention.
2. **Developer experience.** One policy value; queue semantics unchanged for every other job;
   the warm job's history (yields, promotion) is in its record.
3. **UI polish.** The run dock can say exactly what happened ("paused for your build").

## Consequences
- The proposed `warm.yield.ide` budget (ADR 0314) gates the hand-over latency.
- If C-05's `PriorityPolicy` ever gets a reversible Linux mechanism (cgroup `cpu.weight`,
  ADR 0171's alternative), `priority_restorable` becomes true and promotion is used there
  too, without code changes here.

## How to overrule
Prefer keeping work on Linux: `queue.set_warm_yield(WarmYield::Wait)` at startup (or change
`WarmYield::auto`). FIFO for warm jobs: drop the insertion in `Inner::enqueue`.
