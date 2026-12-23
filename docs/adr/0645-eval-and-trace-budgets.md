# 0645 — Budgets: `eval.inline` p95 ≤ 20 ms and `trace.overhead` ≤ 1.15 × the untraced request p50 (proposed TOML)

**Status:** accepted · Lead, 2026-12-23: both entries applied to `perf/budgets.toml` (38 budgets) and listed under `phoenix` in `fixtures/manifest.toml`.
**Date:** 2026-12-22 · **Decided by:** implementing agent for C-20, under spec §13.0 · **Tickets:** C-20 · **Related:** ADRs 0640, 0642, 0643; `debug.idle_overhead` (DBG-01)

## Context
C-20 must propose two budgets as exact TOML, and emit both as real metrics:
- `eval.inline`, from request to result;
- `trace.overhead`, the request p50 overhead while a trace runs.

`perf/budgets.toml` is protected, so the lead adds the entries.

## Research
- **What `eval.inline` covers.** The time from `RuntimeClient::evaluate` to a decoded
  `EvalOutcome::Value`. That includes:
  - the request frame;
  - in the app VM, building the env from the buffer (file, module, line, aliases and
    imports from the buffer text, ADR 0648);
  - `Code.string_to_quoted` and `Code.eval_quoted`;
  - the keeper process that holds the value;
  - the first page of the value as a `TermView`.

  The paint of the inline card is a frame tick after that (ADR 0430's split). The
  expression is the acceptance one, `Shop.Catalog.list_products() |> length()`. It
  queries the fixture's Agent-backed catalog.
- **Measured** with the gated `live_elixir` test (`evaluate_in_the_running_app`). Host release
  build, phoenix fixture with its deps compiled, 100 runs after warm-up:

  | OTP / Elixir    | load  | p50          | p95          |
  |-----------------|-------|--------------|--------------|
  | 29.2 / 1.19     | ~8–10 | 0.42–0.52 ms | 0.50–0.73 ms |
  | 27.3.4 / 1.19.7 | ~10   | 0.62 ms      | 0.73 ms      |
- **What `trace.overhead` covers.** The cost a running trace adds to each traced request.
  The trace is on `ProductController.index/2` with a meta pattern (ADR 0643), and its
  bounds are high enough not to stop mid-run (1,000 calls, 60 s).
  - Each round runs 100 sequential keep-alive `GET /api/products` untraced and 100 with
    the trace on; odd rounds run the traced half first.
  - The ratio for a round is the traced p50 divided by the untraced p50.
  - 16 interleaved rounds; the metric is the median ratio. That is the same shape as
    `debug.idle_overhead`, interleaved and alternated so drift in the machine's load
    cancels. (The first version, 10 rounds always untraced first, read 1.145 once at
    load ~20, with rounds from 0.96 to 1.36.)
- **Measured:**
  - OTP 29.2: ratio 0.962–1.073 over the 10-round runs (load ~8–17), once 1.145 at load
    ~20–25 (rounds 0.96–1.36); 1.063 with 16 alternating rounds (rounds 1.01–1.15,
    +163 µs on 2.5 ms requests, load ~13).
  - OTP 27.3.4: 0.98–1.02 (+84 µs at p50 on ~1.0 ms requests at load ~10).
  - The first design, a `call` flag on all processes, cost ~0.25 ms per request
    (ratio ~1.25). Every process paid for the session's trace check. ADR 0643 replaced it.
- **Comparators:**
  - A dev's mental model is the IEx prompt: a result as soon as the line is entered.
  - The 16 ms frame is the real bar: a result that arrives within a frame or two of the
    keypress feels inline.

## Decision
Proposed TOML, for `perf/budgets.toml`, exactly:

```toml
# Evaluate Selection (C-20; ADRs 0640, 0645, 0648): RuntimeClient::evaluate leaves the
# IDE -> the decoded result (keeper made, first page of the value as a TermView). In the
# running phoenix app (`mix phx.server` through the helper), the acceptance expression
# `Shop.Catalog.list_products() |> length()` evaluated in ProductController's env, 100
# runs. Gated test live_elixir evaluate_in_the_running_app, release build (prints
# `PERF eval.inline`). 2026-12-22: p95 0.50-0.73 ms (OTP 29.2), 0.73 ms (OTP 27.3), load
# ~8-10. The paint is a frame tick later (ADR 0430), not budgeted.
[[budget]]
metric = "eval.inline"
fixture = "phoenix"
percentile = 95
unit = "ms"
threshold = 20.0

# Call-trace overhead (C-20; ADRs 0642, 0643, 0645): median over 16 interleaved rounds
# (alternating which half goes first) of (request p50 with ProductController.index/2 traced, 100 sequential keep-alive
# GET /api/products) / (the same 100 requests untraced). OTP 27+ trace session, meta
# pattern, no process flags. Gated test live_elixir trace_calls_in_the_running_app (prints
# `PERF trace.overhead`). 2026-12-23, 16 rounds: 1.063 (OTP 29.2; +163 us), 0.980
# (OTP 27.3), load ~10-14; 10-round runs before: 0.96-1.15.
[[budget]]
metric = "trace.overhead"
fixture = "phoenix"
unit = "x-floor"
threshold = 1.15
```

The gated test asserts the same thresholds: p95 ≤ 20 ms, ratio ≤ 1.15.

## Alternatives considered
- **`eval.inline` at 5 ms.** Rejected: it is ~7× the measurement and would trip on a
  loaded runner's GC pause, with no user-visible gain. 20 ms keeps the result within a
  frame or two, for heavier expressions (closures, small Ecto queries) too.
- **`eval.inline` from the keypress to the painted card**, through the GUI driver.
  Rejected as the budgeted figure: under Xvfb it is dominated by the frame tick
  (U[0, 16 ms]), which ADR 0430 reports beside a budget, not in it. The
  `IRIDIS_PERF_LIVE=eval` driver shows the card for the screenshots.
- **`trace.overhead` at 1.05**, like `debug.idle_overhead`. Rejected: an idle debugger
  does nothing per request, while a trace does real work for every call (a message with
  args and the caller line, then the return). +5% of a ~1 ms request is 50 µs, inside the
  run-to-run noise (0.94–1.15 measured). 1.15 still catches a regression to flag-based
  tracing (~1.25), but a heavily loaded machine can come close to it: the test's 16
  alternating rounds are what keep it stable.
- **Overhead as absolute µs.** Rejected: it does not port across machines. The ratio is
  how `debug.idle_overhead` is stated.

## Consequences
- Both metrics come from one gated test run (`IRIDIS_ELIXIR_TESTS=1 cargo test -p
  ide-runtime --release --test live_elixir -- --ignored --nocapture --test-threads=1`).
- The lead adds the TOML to the protected `perf/budgets.toml`.
