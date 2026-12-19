# DBG-05 — Variables, evaluation, watches, conditions and log points: measurements

Ticket DBG-05, ADRs 0570–0578.
- **Engine:** `helper/src/iridis_dbg.erl`, `iridis_dbg_vars.erl`, `iridis_dbg_eval.erl` and
  `iridis_dbg_compile.erl`.
- **Host:** `crates/ide-debug` (model, session, wire) and `crates/ide-runtime` (`TermView`
  over `TermPart`).
- **UI:** `crates/ide-ui/src/debug_ui/console.rs`, plus DBG-10's panel, gutter and
  breakpoint editor.
- **Gated test:** `crates/ide-debug/tests/values_elixir.rs`, with its fixture module in
  `crates/ide-debug/tests/support/variables.ex`. The module is copied into the shop as
  `lib/shop/variables.ex`, because `fixtures/` is protected.

**Machine:** the Linux development machine (16 hardware threads), shared with other
agents. Each figure gives the 1-minute load average. **Cell:** Elixir 1.20.5 / OTP 29.2.
Helper beams were compiled with OTP 27 (`cargo xtask helper`). **Host:** release build.

## How it is measured

```sh
. ~/.local/iridis-toolchains/env.sh
IRIDIS_ELIXIR_TESTS=1 HEX_OFFLINE=1 cargo test --release -p ide-debug --test values_elixir \
    -- --ignored --nocapture --test-threads=1
IRIDIS_ELIXIR_TESTS=1 HEX_OFFLINE=1 cargo test --release -p ide-debug --test session_elixir \
    --test stepping_elixir -- --ignored --nocapture --test-threads=1
```

The setup is DBG-03's: a copy of `fixtures/phoenix` started with `+D` through `RuntimeRun`,
with the real `DebugSession` bound to it (`docs/perf/dbg-03-session.md`).

## Cost per hit of conditions and log points

A loop in `Shop.Stepping.Vars` hits a breakpoint at line 128 on every iteration. Each mode
is timed in the VM (`:timer.tc`) in a spawned process. The cost per hit is the loop's time
with the breakpoint, minus its time without one, divided by the hits. Each figure is the
median of 7 repetitions inside one run.
- **False condition:** `n < 0`, 2,000 hits; the process never stops.
- **Hit count only:** "only hit 2³⁰", 2,000 hits; no code runs.
- **Log point:** `n=#{n} acc=#{acc}`, 500 hits. Each run stays below the 1,000 messages a
  second limit, and `log_dropped` is checked to be 0.

| Run | Load | False condition | Hit count only | Log point |
|---|---|---|---|---|
| 1 | 5.4 | 22.9 µs | 1.7 µs | 78.9 µs |
| 2 | 18.2 | 27.2 µs | 1.9 µs | 76.0 µs |
| 3 | 21.1 | 49.9 µs | 3.8 µs | 115.7 µs |
| 4 † | 8.3 | 40.8 µs | 3.4 µs | 54.9 µs |
| 5 † | 9.7 | 42.9 µs | 3.8 µs | 92.4 µs |
| 6 | 7.6 | 33.0 µs | 6.9 µs | 51.8 µs |
| **Median** | | **37 µs** | **3.6 µs** | **77 µs** |

† A release build of `ide-ui` was running in Docker at the same time.

**Where the time goes in a false condition:** the guard's hit and a message to the agent,
then one decider process per hit. It runs the condition, compiled once per breakpoint
(ADR 0574), against the frame's binding.
- **Decider context:** it used to be rebuilt each hit. Now the agent caches a lean one,
  keyed by the module's table: only the captures and the hygiene analysis, no labels. That
  took a false condition from about 50 to about 20 µs at low load.
- **Log points:** they pay the same, plus rendering the `#{}` template, masking, and the
  `log` event to the host.

**Errors are never swallowed:** a condition that raises stops the process with
`condition_error` (the UI posts a notice and marks the breakpoint `!`). The gated test
checks this with `nope.x == 1`.

## Evaluation latency

Round trip is `DebugSession::evaluate` until the answer is in a published snapshot. VM
time is the engine's `us` for the evaluation itself. Both are from run 6 (load 7.6). The
round trip is rounded up to the test's 0.25 ms poll.

| Expression | Round trip | In the VM |
|---|---|---|
| `Map.keys(conn.params)` (controller frame) | 0.76–1.04 ms | 306–326 µs |
| `get_format(conn)` (import from `use ShopWeb, :controller`) | 0.52 ms | 213–229 µs |
| `Catalog.list_products() \|> length()` (the module's alias) | 0.51 ms | 80–92 µs |
| `x * 100`, first in a module (environment built from source) | 4.8–15 ms | 4.3–13.7 ms |
| `__MODULE__` (environment cached) | 0.26–1.3 ms | 49–139 µs |
| `raise ArgumentError, "boom"` (error formatted) | 2.3 ms | 1.9–2.0 ms |
| `Process.sleep(:infinity)` | 5,001 ms | timeout, the process killed |

- **First evaluation in a module:** most of its time is building the environment from the
  source's `alias`, `import`, `require` and `use` at the line (ADR 0571). It is cached per
  module and line after that.
- **Timeouts:** the default is 5 s. The evaluator is killed and the paused process is not
  affected.

## The paused process does not run

- `erl_debugger:stack_frames` needs the process suspended. Each suspend and resume pair
  costs the paused process one reduction (12 → 13).
- So the stop's frame reader stays alive while the process is paused. It is a holder of
  its frame copy (ADR 0570), and evaluations and value pages ask the holder, not the
  process.
- The gated tests read the paused process's `reductions` before and after each test's
  evaluations, pages and watches, and assert they are equal:
  - `variables_and_evaluation_on_phoenix`, 8 evaluations, including a syntax error, an
    error, a compile error and a timeout;
  - `controller_frame_watches_and_reductions_on_phoenix`, 4 evaluations, one watch and a
    result page.
- All six runs passed.

## `debug.break` does not regress

`session_elixir`, 60 stops per run, p95 budget 10 ms (ADR 0494):

| Run | Load | `debug.break` p50 / p95 | `debug.step` p50 / p95 |
|---|---|---|---|
| 1 | 7.2 | 0.400 / 0.524 ms | 1.193 / 1.630 ms |
| 2 | 6.9 | 0.415 / 0.547 ms | 1.200 / 2.889 ms |
| 3 | 7.0 | 0.455 / 0.574 ms | 1.483 / 3.250 ms |

- **Against DBG-04:** it recorded `debug.break` p95 0.53 ms at load 6–9. The same load
  here gives 0.52–0.57 ms.
- **On the stop path, DBG-05 adds:**
  - `hold => true` on the reader;
  - the agent keeping the holder's pid;
  - one map lookup for breakpoint options when the breakpoint has none.
- **What waits for a stop:** watches are evaluated after the stop is sent, in one EVALUATE
  per stop. A stop is never held back for them.
- **Earlier runs at higher load:**

  | Load | p50 / p95 |
  |---|---|
  | 15 | 0.865 / 1.029 ms |
  | 20 | 0.770 / 0.958 ms |
  | 23 | 0.504 / 0.687 ms |

- `stepping_elixir` passed (17 scenarios).

## The UI thread

Nothing in DBG-05's UI waits on the VM. Commands are `try_send`, and answers come with the
next snapshot.
- **Per snapshot,** the console does one pass over its pending entries, and takes the new
  log lines counted by `stats.logs` (at most 1,000 are kept in the model, 500 in the
  transcript).
- **Lists:** the Console and Watches tabs are `uniform_list`s, so only visible rows are
  laid out.
- **Screenshots** (`docs/demo/img/dbg05-*.png`): taken under Xvfb at 1440×900 with the
  hold driver: `IRIDIS_PERF_DEBUG=hold` with `IRIDIS_PERF_DEBUG_EVAL`,
  `IRIDIS_PERF_DEBUG_WATCH` and `IRIDIS_PERF_DEBUG_TAB`. The stop was shown 23 ms after
  the hit.
