# 0310 — Warm-on-open jobs make way for user jobs: overtake when queued; promote, or a bounded wait then requeue, when running

**Status:** accepted (implementing agent; lead reviews)  
**Date:** 2026-12-18 · **Decided by:** implementing agent for C-08/C-13, under spec §13.0 · **Tickets:** C-08 (T5; uses C-05)

## Context
T5 allows no IDE-started compiles except opt-in warm-on-open, and says "user-triggered
compiles and tests take priority". C-08: warm-on-open runs at reduced priority through the
C-05 queue, so it yields to user-started jobs and never races a user build.

The C-05 queue is FIFO per build root. A warm compile submitted at open would make the
user's first compile wait behind it, running at nice 10 the whole time. Two cases need a
rule:
- a warm job still *queued* when a user job arrives;
- a warm job already *running* on the user job's build root.

On Linux without `CAP_SYS_NICE` (this machine; most desktops) a lowered process can't be
raised again (ADR 0171).

## Research
All on this machine: i7-11850H, 16 threads, Linux 6.8, `RLIMIT_NICE` 0, Elixir 1.20.5 /
OTP 29.2, the committed `phoenix` fixture with its deps fetched (cold dev compile 8.0–8.6 s,
43.7 CPU-s). The machine was shared with other agents (load average 5–55). Every run is in
`docs/perf/c-08-c-13.md`.

- **What a killed compile keeps.** `mix compile`, SIGTERM to its group at *k* s, then a
  second `mix compile`:

  | k | second compile |
  |---:|---:|
  | 2 s | 8.0 s (nothing kept) |
  | 4 s | 7.05 s |
  | 6 s | 4.38 s |
  | — (full compile) | 8.0 s |

  Mix keeps every dependency it finished. The ones in progress start again (Elixir compiles
  several at once). So stopping a warm compile wastes the in-progress work: early on, that
  is everything; later, only the last few dependencies.
- **Stop latency.** A requeued warm compile hands over the build root in 45 ms on an idle
  machine (gated test `a_user_compile_arriving_mid_warm_up_gets_the_build_root`). Under
  load (5–55) it is 0.11 s median, 0.34 s p95 and 0.88 s max over 84 requeues (the
  example's `queue_wait`).
  The time goes to SIGTERM, the BEAM's `init:stop`, and the job thread's requeue.
- **Mix's lock never fired.** In every run `mix_lock_wait` stayed 0. The queue serializes
  first, so the user job never waited on a half-stopped warm compile's build lock.
- **Under contention the lowered job is starved.** CFS weights are 1024 for nice 0 and 110
  for nice 10.
  - With an Expert stand-in (a compile into its own build path at nice 10, as Expert's
    engine does at open), the warm compile and Expert share the CPU equally.
  - With other nice-0 load, a nice-10 job gets about 10 % of a contended CPU, so its rest
    can take minutes. The user's own job at nice 0 would get its full share.
  - Model: requeueing is faster iff the lost work *L* < (*s_u*/*s_w* − 1) × the remaining
    work, where *s_u* and *s_w* are the shares a nice-0 and a nice-10 job get. That is never
    true on an idle machine, true early in the compile when Expert competes, and almost
    always true under nice-0 load.
- **Policies measured** (the example, user `mix compile` clicked *d* s after open; two
  rounds, each iteration running every policy, 5 samples per cell and round). Median seconds
  from click to done; the largest value of all is in the last column.

  | scenario, policy | d = 0 | 2 | 4 | 6 | 9 | max |
  |---|---:|---:|---:|---:|---:|---:|
  | no Expert, Requeue | 8.65 | 7.73–8.02 | 6.53–6.55 | 3.48–4.64 | — | 59.1 |
  | no Expert, Wait | 8.87 | 7.06–7.30 | 5.39–5.41 | 3.23–3.63 | — | **120.6** |
  | no Expert, Bounded (bound = run time) | 9.72 | 9.25 | 6.38 | 3.91 | — | 23.7 |
  | Expert, Requeue | 11.39 | 10.24–13.51 | 9.08–14.50 | 6.34–7.48 | 4.73–5.97 | 42.8 |
  | Expert, Wait | 11.39 | 10.00–10.34 | 8.23–8.58 | 6.07–6.18 | 3.41–3.53 | **67.4** |
  | Expert, Bounded (bound = run time) | 11.67 | 11.14 | 8.88 | 6.06 | 3.33 | 56.3 |

  Ranges are the medians of the two rounds; the first Bounded rule was measured in round 2
  only. Waiting has the best median almost everywhere: it keeps the in-progress work, and
  most of the time the lowered job still gets the CPU. Its tail is the problem: 120.6 s once
  (load 48, the warm job starved behind nice-0 work), 67 s, 60 s. Every policy has load
  tails, because the user's own compile slows too. Only `Wait` has no upper limit.
- **A bound equal to the run time is too short.** Out of 50 `Wait` samples with d ≥ 3 s,
  the hand-over took more than 1× the run time in 28, more than 2× in 11, and more than 3×
  in 6. Those 6 are exactly the tail: 117, 60, 25.5, 22.7, 19.2 and 14.2 s. With bound
  = 1× (the first rule), the warm job is stopped just before it would have finished. Before
  3 s, Mix has kept nothing (k = 2 above), so waiting buys nothing there; requeueing at once
  is as good as `Requeue`, the best policy at d = 0.
- **The shipped rule, round 3** (3 iterations, load 1.4–39 with spikes of several minutes;
  all three policies interleaved; tables 5–6 of the perf report):
  - At d = 2 it requeued every time and matched `Requeue` (8.48 vs 7.99 s without Expert,
    9.67 vs 9.60 s with it).
  - At d = 4 and 6 without Expert it never requeued, and it had the round's best medians
    (4.77 and 2.86 s).
  - With Expert at d = 4 and 6 a spike made the bound fire in 2 of 3 runs. That cost the 3×
    wait on top of a requeue: 17.8 and 24.8 s medians against `Requeue`'s 8.1 and 6.0 s.
  That case is the rule's known weakness, since it cannot tell starvation from slow
  progress (option E).
- **Promote where possible.** macOS and Windows restore priority without privilege (ADR
  0171). There the warm job can simply become normal priority and keep all its work.

## Alternatives

### D1. A warm job still queued

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. A user job is inserted before the first queued warm compile on its build root (a queued warm `deps.get` keeps its place)** | The user never waits for a warm compile that has not started | One rule in `enqueue` | Warm rows move down and are announced as `Queued` | — |
| B. FIFO | The user waits for a whole lowered compile | — | "Queued behind warm-up" | Violates T5's priority |

### D2. A warm compile running on the user job's build root

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. `WarmYield::auto()`: promote (restore normal priority, count as user work so Expert yields) where `priority_restorable()`; otherwise `Bounded { requeue_below: 3 s, factor: 3 }`. A warm compile younger than 3 s is requeued at once; an older one gets up to 3× its run time to finish, then it is requeued** | No waste where the OS allows. On Linux: matches `Requeue` early and `Wait` later (the bound fired only in Wait's tail), and caps the wait at 3× run time + one compile at normal priority | One enum with parameters, settable per queue (`set_warm_yield`) | `JobEvent::Yielded { requeued }`: "paused for your build" or "continues at normal priority" | Heuristic tuned on one fixture; bigger projects keep more per killed compile, so the bound errs toward waiting |
| B. Wait (keep it running lowered) | Best median; starved under nice-0 load, unbounded (120.6 s observed) | Simplest | "Queued behind warm-up" | The user's build effectively runs at background priority (T5) |
| C. Requeue (stop at once, user job first, warm job queued again) | Bounded by one cold compile + ≤ 0.9 s; 0.2–1.4 s worse median than waiting from d = 2 s on | Simple | Same as A | Throws away up to all the in-progress work |
| D. Bounded with bound = run time (≥ 0.5 s) | Measured worse than both B and C at d ≤ 4 s: it stops the warm job just before it would finish | — | — | — |
| E. A starvation detector (the warm process's run-queue delay from `/proc/<pid>/task/*/schedstat`; requeue when it mostly waits for a CPU) | Would requeue exactly when starved, at any project size | Linux-only code in `ide-proc`, polled while a user job waits | Same as A | More moving parts; thresholds still need measuring with Expert at the same nice |
| F. Cancel the warm job for good | Same waste as C, and the test env etc. never get warmed | — | — | — |

### D3. User jobs that don't compile, and a warm `deps.get`

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. A user job that does not compile (`deps.get`, `clean`, `deps.update`) always requeues a running warm compile at once: its work may be invalidated and is not what the user waits for. A running warm `deps.get` is never stopped (the user's job needs the deps too), only promoted where possible** | No compile racing a dependency change; no half-fetched deps | Kind-based, in `make_way_locked` | — | — |
| B. Same rule for every pair | A user compile would kill the `deps.get` it depends on, then fail with "run mix deps.get" (observed in the first measurement round) | — | — | — |

## Decision
D1 A, D2 A, D3 A.

API:
- `JobQueue::warm_yield` and `set_warm_yield`;
- `WarmYield::{Promote, Bounded { requeue_below, factor }, Requeue, Wait}`, with
  `WarmYield::auto()` and `WarmYield::bounded()`;
- `Record::yields` and `Record::promoted`;
- `Counters::warm_yields`;
- `JobEvent::Yielded`.

Under `Bounded`, the job thread decides when the user job arrives, since it knows the run's
age. At the bound it checks that a user job still waits on the build root (the first one,
else the earliest). If none does, for instance because the user cancelled, the warm job
keeps running, and the next user job asks again.

A requeued job keeps its id, its first start time and its output. Both runs are known to
the queue, so `scan_audit` does not count them.

## Reasoning
1. **Performance.**
   - On every OS, the user's job gets the build root at once or within a bound that the
     measurements put only in the tail.
   - Where the OS allows it, nothing is thrown away.
   - On Linux, the rule follows the better measured policy in each regime: requeue while
     nothing would be kept, wait while the warm job is making progress. It requeues when
     waiting has already taken 3× what the warm job did; at that point the warm job is
     starved and the user's compile at normal priority is the faster path.
2. **Developer experience.** There is one policy value, and its parameters can be tuned
   without code changes. Queue semantics are unchanged for every other job. The warm job's
   history (yields, promotion) is in its record.
3. **UI polish.** The run dock can say exactly what happened ("paused for your build").

## Consequences
- ADR 0314 proposes the `warm.yield.handover` budget. It gates the stop latency, from the
  requeue decision to the user job's spawn.
- If C-05's `PriorityPolicy` ever gets a reversible Linux mechanism (cgroup `cpu.weight`,
  the alternative in ADR 0171), `priority_restorable` becomes true. Promotion is then used
  there too, without code changes here.
- Option E is the follow-up if field data shows the bound firing too late on big projects.

## How to overrule
- Prefer always keeping the work: `queue.set_warm_yield(WarmYield::Wait)` at startup.
- Prefer the simplest bounded rule: `WarmYield::Requeue`.
- Tune the default: change `WarmYield::bounded`.
- FIFO for warm jobs: drop the insertion in `Inner::enqueue`.
