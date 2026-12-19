# DBG-04 — Stepping: measurements

Ticket DBG-04, ADRs 0560–0566. Engine: `helper/src/iridis_dbg.erl` and
`iridis_dbg_step.erl`. Host: `crates/ide-debug`. Gated tests:

- `crates/ide-debug/tests/session_elixir.rs`, which measures `debug.step`;
- `crates/ide-debug/tests/stepping_elixir.rs`, the table of stop sequences.

Fixture module: `crates/ide-debug/tests/support/stepping.ex`. It is copied into the shop as
`lib/shop/stepping.ex`, because `fixtures/` is protected.

**Machine:** the Linux development machine (16 hardware threads), shared with other
agents. Each table gives the 1-minute load average. **Cell:** Elixir 1.20.5 / OTP 29.2.
Helper beams were compiled with OTP 27 (`cargo xtask helper`). **Host:** release build.

## How it is measured

```sh
. ~/.local/iridis-toolchains/env.sh
IRIDIS_ELIXIR_TESTS=1 cargo test --release -p ide-debug --test session_elixir \
    --test stepping_elixir -- --ignored --nocapture --test-threads=1
```

The setup is as in DBG-03 (`docs/perf/dbg-03-session.md`): a copy of `fixtures/phoenix`
(dependencies from the local Hex cache, `HEX_OFFLINE=1`), started with `+D` through
`RuntimeRun`. The real `DebugSession` is bound to it, with a timestamped `notify` and a
60 Hz frame-tick thread.

## `debug.step` (budget: p95 ≤ 15 ms, ADR 0494)

`debug.step` is a **real step over** (DBG-04 replaces ADR 0535's CONTINUE stand-in):
- a request stops at `ProductController.index/2` line 7, with a breakpoint on 7 only;
- the clock starts at `DebugSession::step_over`;
- it stops at the redraw request for the step's stop at line 9, which steps over
  `Catalog.list_products/0`.

There are 60 samples per run, after 5 warm-up rounds. Step into (7 → `Catalog.list_products/0`,
whose first line event is 28) and step out (back to line 9) are measured the same way,
with 30 samples per run, and reported only.

| Run | Load | step p50 | **step p95** | step max | into p50 | into p95 | out p50 | out p95 |
|---|---|---|---|---|---|---|---|---|
| 1 | 2.0–6.1 | 1.48 ms | **1.93 ms** | 2.75 ms | 1.02 ms | 1.47 ms | 1.32 ms | 1.60 ms |
| 2 | 6.9–8.8 | 1.19 ms | **1.56 ms** | 2.07 ms | 0.73 ms | 0.98 ms | 0.95 ms | 1.20 ms |
| 3 | 8.8–8.3 | 1.15 ms | **1.73 ms** | 3.62 ms | 0.75 ms | 0.85 ms | 0.98 ms | 1.05 ms |
| **median** | | **1.19 ms** | **1.73 ms** | | **0.75 ms** | **0.98 ms** | **0.98 ms** | **1.20 ms** |

**The budget is met with about 8× headroom.**
- Every step costs one STEP request and its answer, the RESUMED event, and the STOPPED
  event with frames and variables.
- In the engine, the step reads one suspended stack walk to get the start depth, and adds
  the family lines.
- At each hit of a step line by the stepping process, the engine reads the depth with one
  more suspended stack walk, without values.

In the same runs, `debug.break` p95 was 0.56, 0.53 and 0.48 ms (median 0.53 ms; budget
10 ms). That does not regress DBG-03's 1.06 ms. The frame-tick wait was p50 8.8 ms and
p95 11.2 ms (not budgeted, ADR 0430).

Before DBG-04, `debug.step` was measured with the stand-in under DBG-03: p95 3.05 ms at
load 14–21.

## The flaky budget test

`debug_break_and_step_budgets_on_phoenix` failed under parallel load with "no redraw
requested after the change", then a poisoned-mutex panic. The worker publishes the snapshot
before it calls `notify`, so the test could see the stop before the redraw request was
recorded.

`Ui::notify_after` now waits up to 10 s for the request, and never panics while holding
the lock. Every lock in the shared support is taken poison-safe.

The fix was run with both gated binaries in parallel (default test threads, load 8): it
passed twice. It also passed in the three `--test-threads=1` runs above.

A second race of the same kind was found while writing the step measurement. After a step
command, the previous stop of the same process is still in the snapshot until the worker
applies the command. `stepped_to` therefore waits for a stop decoded after the command.

## Stop sequences (`stepping_elixir.rs`)

There are 15 table scenarios, plus two processes stepping at once and run to a line that
cannot be stopped at. All pass in each of the three runs. The process, function and line of
each stop:

| Scenario | Sequence |
|---|---|
| recursion, over | recursion:26 → 27 → run:12 |
| recursion, into/deeper/out | recursion:26 → fact:20 → 21 → (into) fact:20 → (out) fact:22 → (over) recursion:27 → (out) run:12 |
| case/cond/with, all match | branches:34 (breakpoint on 33, moved) → 38 → 40 → 41 → 44 → 45 → 46 → run:12 |
| case/cond/with, the with's `else` | branches:34 → 38 → 40 → 44 → `-branches/1-fun-0-`:48 → run:12 |
| comprehension, over | comprehension:57 → 58 → 59 → run:12 |
| comprehension, into | comprehension:57 → `-comprehension/1-fun-0-`:57 (×3, once per element of `[1, 2, 3]`) → comprehension:58 |
| try/rescue, over | rescuing:64 → 65 → 67 (the handler) → 68 → run:12 |
| try/rescue, into the raising callee | rescuing:64 → 65 → risky:74 → 75 → (over the raise) rescuing:67 |
| dynamic call `f.(n)` | dynamic:98 → 99 → (into) fact:20 → 21 → 22 → (out) dynamic:100 |
| run to cursor | recursion:26 → (run to 22) fact:22, the deepest call first → (run to 27) recursion:27 |
| pipeline, into and over | Pipes.caller:148 → Pipes.sorted:155 (the outer call's line first) → 154 → caller:149 → run:142 |
| pipeline, into and out | caller:148 → sorted:155 → (out) caller:149 |
| `GenServer.call` | via_genserver:80 → (into) **Other** `Counter.handle_call`:131, "continued in" → (Other over) 132 → (Other continue) **Main** via_genserver:81 |
| Agent fun | via_agent:86 → (into) **Other** `-via_agent/1-fun-0-`:86 → (Other continue) **Main** via_agent:87 |
| Task fun | via_task:92 → (into) **Other** `-via_task/1-fun-0-`:92 and **Main** via_task:93 → (Other over) Other exits while stepping → (Main over) run:12 |
| two processes at once | twice:105 → 106 → 107 in each of two processes, both step commands sent together |
| run to an unbreakable line | line 3 (a comment): refused (`not_in_function`), the process stays paused at 105 |

- **Other processes keep running.** The HTTP endpoint answered 200 while a process was
  paused in the GenServer, the Agent or the Task, and between the two processes' steps.
- **Line metadata.** Lines are as the compiler marks them. Bare 2-tuple literals are filed
  under the `def` line (DBG-06), so the fixture uses 3-tuples. A pipeline's outer call line
  comes first.

Command → the step's stop in the model across all the table's steps. These are reported,
not budgeted, and have no redraw. They include the first instrumentation of a module a
step into enters (about 10–15 ms), and both processes of the two-at-once case:

| Run | Load | over p50 / p95 (n = 41) | into p50 / p95 (n = 7) | out p50 / p95 (n = 4) | follow p50 / max (n = 3) |
|---|---|---|---|---|---|
| 1 | 8.3 | 1.38 / 6.74 ms | 2.96 / 5.68 ms | 1.47 / 2.33 ms | 5.42 / 21.2 ms |
| 2 | 7.5 | 2.14 / 9.30 ms | 4.92 / 8.30 ms | 2.23 / 2.45 ms | 6.30 / 22.7 ms |
| 3 | 7.9 | 2.30 / 9.79 ms | 5.69 / 8.50 ms | 2.30 / 2.53 ms | 6.91 / 19.3 ms |

"Follow" covers a step into that continues in another process. Its maximum is the first
`GenServer.call`, which instruments `Shop.Stepping.Counter` on the way.

## DBG-02's gated test

`crates/ide-runtime/tests/debug_elixir.rs` passes with the new module rule (ADR 0561).
- A cleared breakpoint's module stays instrumented while a paused process is in it
  (`kept => in_use`). The disk code is back once the process has left.
- The pending restore is now reached by a request blocked in `Shop.Catalog`'s disk code,
  while the catalog Agent is suspended.
