# C-20 Evaluate and trace in the running app: performance

Measured on 2026-12-21 and 2026-12-22 on the shared Linux machine (i7-11850H, 16 threads,
Ubuntu 24.04), with other lanes loading it (load average 8–17). Elixir 1.20.5 / OTP 29.2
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

Proposed budget: p95 ≤ 20 ms, which the test asserts. The card's paint is a frame tick
later (ADR 0430) and is not budgeted.

In the GUI driver (`IRIDIS_PERF_LIVE=eval`, release, llvmpipe under Xvfb), the card's
time for the *first* evaluation in a freshly started app was 35–162 ms over three runs. That
evaluation loads the evaluator's and the env's modules into the new VM. The gated test
warms up first, so its samples do not include this.

## `trace.overhead`: request p50 while tracing

Same test file, `trace_calls_in_the_running_app`. The trace is on `ProductController.index/2`
with bounds that do not stop it during a run (1,000 calls, 60 s). Each round runs 100
sequential keep-alive `GET /api/products` untraced, then 100 traced. The metric is the
median over 10 interleaved rounds of (traced p50 / untraced p50).

| Run | OTP | Load | Ratio (median) | Rounds | Untraced p50 | Traced p50 | Added at p50 |
|---|---|---:|---:|---|---:|---:|---:|
| 2026-12-21 (several runs) | 29.2 | 8–10 | 0.962–1.073 | | ~1.0 ms | | |
| 2026-12-21 | 27.3.4.21 | ~10 | 1.019 | 0.94–1.05 | ~1.0 ms | | +84 µs |
| 2026-12-22 | 29.2 | 9–17 | 1.032 | 0.89–1.21 | 3.02 ms | 3.09 ms | +77 µs |
| 2026-12-22 | 27.3.4.21 | 14–17 | 0.992 | 0.50–1.03 | 21.5 ms | 19.4 ms | (noise) |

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
- **Reads (ADR 0644):** the 50 entries came in 8 reads on OTP 29.2 (2026-12-22) and in 49
  on OTP 27.3, where the loaded machine served the requests far apart, so most reads
  found one new call.
- **Untrusted:** a revoked grant starts no VM. Evaluate and trace return `Untrusted`
  before anything is sent.

## `edit.input` does not regress

See the table below (paired runs, release builds of `main` 28ec5d3 and this branch,
Docker `iridis-linux-run:spike`, llvmpipe under Xvfb). On the keystroke path, C-20 adds one
`EntityId` comparison in `on_edits` (is this the buffer the result card belongs to?). The
trace marks are line decorations, set only when a trace changes. The result card is an
overlay built only while a result exists.

## Reproduce

```sh
. ~/.local/iridis-toolchains/env.sh   # OTP 29.2; for OTP 27, put elixir-1.19.7-otp-27 and otp-27.3.4.21 first
IRIDIS_ELIXIR_TESTS=1 cargo test -p ide-runtime --release --test live_elixir -- --ignored --nocapture --test-threads=1
# The GUI driver (screenshots), in a trusted compiled copy of fixtures/phoenix:
IRIDIS_TRUST_FOR_PERF=1 HEX_OFFLINE=1 IRIDIS_PERF_LIVE=eval target/release/iridis /path/to/phoenix-copy
# edit.input:
IRIDIS_DATA_DIR=$(mktemp -d) IRIDIS_PERF_EDIT=out.json IRIDIS_PERF_EDIT_LINES=10000 target/release/iridis /tmp/empty
```
