# C-20 Evaluate and trace in the running app: performance

Measured on 2026-12-21 and 2026-12-22 on the shared Linux machine (i7-11850H, 16 threads,
Ubuntu 24.04), with other lanes loading it (load average 8–35). Elixir 1.20.5 / OTP 29.2
and Elixir 1.19.7 / OTP 27.3.4.21 (the oldest OTP with trace sessions). The decisions are
in ADRs 0640–0648; the proposed budgets are in ADR 0645.

## `eval.inline`: request to result

Gated test `evaluate_in_the_running_app` (`IRIDIS_ELIXIR_TESTS=1`, release build). The
phoenix fixture runs `mix phx.server` through the helper. The test evaluates
`Shop.Catalog.list_products() |> length()` in `ShopWeb.ProductController`'s env 100 times.
Each sample runs from `RuntimeClient::evaluate` to a decoded `EvalOutcome::Value`: the
keeper is made, and the first page of the value is a `TermView`.

| Run | OTP / Elixir | Load | p50 | p95 | max |
|---|---|---:|---:|---:|---:|
| 2026-12-21 (several runs) | 29.2 / 1.20.5 | 8–10 | 0.42–0.52 ms | 0.50–0.73 ms | |
| 2026-12-21 | 27.3.4.21 / 1.19.7 | ~10 | 0.62 ms | 0.73 ms | |
| 2026-12-22 | 29.2 / 1.20.5 | 9–17 | 0.65 ms | 0.77 ms | 0.81 ms |
| 2026-12-22 | 27.3.4.21 / 1.19.7 | 14–17 | 0.47 ms | 0.61 ms | 0.90 ms |
| 2026-12-23 | 29.2 / 1.20.5 | 13–14 | 0.50 ms | 0.58 ms | 0.62 ms |
| 2026-12-23 | 27.3.4.21 / 1.19.7 | 10–13 | 0.42 ms | 0.52 ms | 0.62 ms |

Proposed budget: p95 ≤ 20 ms, which the test asserts. The card's paint is a frame tick
later (ADR 0430) and is not budgeted.

In the GUI driver (`IRIDIS_PERF_LIVE=eval`, release, llvmpipe under Xvfb), the card's
time for the *first* evaluation in a freshly started app was 35–162 ms over three runs. That
evaluation loads the evaluator's and the env's modules into the new VM. The gated test
warms up first, so its samples do not include this.

## `trace.overhead`: request p50 while tracing

Same test file, `trace_calls_in_the_running_app`. The trace is on `ProductController.index/2`
with bounds that do not stop it during a run (1,000 calls, 60 s). Each round runs 100
sequential keep-alive `GET /api/products` untraced and 100 traced; odd rounds run the traced
half first. The metric is the median over 16 interleaved rounds of (traced p50 / untraced
p50). The runs dated before 2026-12-23 used 10 rounds, always untraced first.

| Run | OTP | Load | Ratio (median) | Rounds | Untraced p50 | Traced p50 | Added at p50 |
|---|---|---:|---:|---|---:|---:|---:|
| 2026-12-21 (several runs) | 29.2 | 8–10 | 0.962–1.073 | | ~1.0 ms | | |
| 2026-12-21 | 27.3.4.21 | ~10 | 1.019 | 0.94–1.05 | ~1.0 ms | | +84 µs |
| 2026-12-22 | 29.2 | 9–17 | 1.032 | 0.89–1.21 | 3.02 ms | 3.09 ms | +77 µs |
| 2026-12-22 | 27.3.4.21 | 14–17 | 0.992 | 0.50–1.03 | 21.5 ms | 19.4 ms | (noise) |
| 2026-12-23, 10 rounds, untraced first | 29.2 | 19–25 | 1.145 | 0.96–1.36 | 2.99 ms | 3.34 ms | +345 µs |
| 2026-12-23, 16 alternating rounds | 29.2 | 13–14 | 1.063 | 1.01–1.15 | 2.47 ms | 2.64 ms | +163 µs |
| 2026-12-23, 16 alternating rounds | 27.3.4.21 | 10–13 | 0.980 | 0.75–1.08 | 9.63 ms | 9.45 ms | (noise) |

- The 2026-12-22 OTP 27 run shared the machine with a heavy build: requests took ~20 ms
  instead of ~1 ms, and one round's ratio was 0.50. Its median still holds; its absolute
  numbers say nothing.
- **Before ADR 0643** (a `call` flag on every process with a session-local pattern),
  every request paid ~0.25 ms, traced or not: a ratio of ~1.25.
- Proposed budget: ≤ 1.15 x-floor, which the test asserts.

## Acceptance figures from the same tests

- **Evaluate:** `Shop.Catalog.list_products() |> length()` → `3`. `list_products()` gives a
  3-element list with 5 rows under its first element. A syntax error carries its line,
  `Catalog.get_product!(-1)` gives an `Error` whose message names `NotFound`, and
  `Process.sleep(5_000)` with a 300 ms timeout gives `Timeout`. An expression ending in a secret name (`password`) is masked whole, and a map's
  `api_token` value is masked by key.
- **Trace:** 50 requests to `/api/products` give 50 entries for `index/2`:
  - each with `Plug.Conn` arguments (≤ 480 bytes), the returned conn, a duration and the
    caller (`ShopWeb.ProductController.action/2`, file and line);
  - then the trace stops by itself with reason `calls`.

  Starting the trace (session, meta pattern) took 3.3–4.9 ms. `index/2` itself took
  0.09–0.10 ms at p50.
- **Reads (ADR 0644):** the 50 entries came in 8 reads on OTP 29.2 (both days) and in 17–49
  on OTP 27.3, where the loaded machine served the requests far apart, so most reads
  found one new call.
- **Untrusted:** a revoked grant starts no VM. Evaluate and trace return `Untrusted`
  before anything is sent.

## `edit.input` does not regress

`IRIDIS_PERF_EDIT` (ADR 0153): a 10k-line file and 200 keystrokes, with a fresh data
directory per run.
- **Pairing:** release builds of `main` (28ec5d3) and this branch, in Docker
  `iridis-linux-run:spike`, llvmpipe under Xvfb. 20 interleaved rounds: 10 with `main`
  first, then 10 with the branch first.
- **Measure:** each run's p95, in ms, and the budgeted `input_work_frames_p95`.
- **Load:** 11–35 throughout. Other lanes were building.

| Order | Rounds | `main` work p95 | branch work p95 | `main` painted p95 | branch painted p95 | frames p95, `main` / branch | lost |
|---|---:|---:|---:|---:|---:|---|---|
| `main` first | 10 | 4.00 | 4.70 | 13.67 | 17.94 | 0.20–0.37 / 0.21–0.37 | 1 / 0 |
| branch first | 10 | 4.11 | 4.65 | 13.59 | 15.46 | 0.19–0.35 / 0.15–0.38 | 0 / 0 |

(The numbers are medians over the rounds.)

- **Two modes.** Every run falls into one of two modes, whichever binary it is:
  - a fast mode: draw p50 ~1.5 ms, work p95 ~3.3–3.7 ms;
  - a slow mode: draw p50 ~2.2–2.7 ms, work p95 ~4.4–6.4 ms.
- **Within a mode the binaries match.** Fast-mode pairs: draw p50 1.49 / 1.50 and 1.59 / 1.61 ms. Slow-mode pairs: 2.52 / 2.42 and 2.19 / 2.34 ms.
- **What differs is how often each binary landed in the slow mode:** `main` 10 of 20 runs, the branch 15 of 20. Under load 11–35, that decides the medians.
- **Both stay far inside the budget.** The budget is p95 ≤ 1 frame. Both binaries are at 0.15–0.38 frames, and no keystroke was lost on the branch.
- **On the keystroke path, C-20 adds:**
  - one `EntityId` comparison in `on_edits` (is this the buffer the result card belongs to?);
  - in the gutter's paint, a range lookup in an empty list of trace marks.

  Trace marks are set only when a trace changes. The result card is an overlay built only
  while a result exists. Its anchor uses rope lookups, so there is no copy of the buffer per
  frame.
- **To do:** a rerun on a quiet machine would settle the mode split. It is listed in the
  report to the lead.

## Reproduce

```sh
. ~/.local/iridis-toolchains/env.sh   # OTP 29.2; for OTP 27, put elixir-1.19.7-otp-27 and otp-27.3.4.21 first
IRIDIS_ELIXIR_TESTS=1 cargo test -p ide-runtime --release --test live_elixir -- --ignored --nocapture --test-threads=1
# The GUI driver (screenshots), in a trusted compiled copy of fixtures/phoenix:
IRIDIS_TRUST_FOR_PERF=1 HEX_OFFLINE=1 IRIDIS_PERF_LIVE=eval target/release/iridis /path/to/phoenix-copy
# edit.input:
IRIDIS_DATA_DIR=$(mktemp -d) IRIDIS_PERF_EDIT=out.json IRIDIS_PERF_EDIT_LINES=10000 target/release/iridis /tmp/empty
```
