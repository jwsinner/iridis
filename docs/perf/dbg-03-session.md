# DBG-03 — Debug host session: measurements

Ticket DBG-03, ADRs 0530–0536. Crate: `crates/ide-debug`. Gated test:
`crates/ide-debug/tests/session_elixir.rs`, with support script
`crates/ide-debug/tests/support/session_lab.exs`.

**Machine:** the Linux development machine (16 hardware threads), shared with other
agents. Each table gives the 1-minute load average. **Cell:** Elixir 1.20.5 / OTP 29.2.
Helper beams were compiled with OTP 27 (`cargo xtask helper`). **Host:** release build.

## How it is measured

```sh
. ~/.local/iridis-toolchains/env.sh
IRIDIS_ELIXIR_TESTS=1 cargo test --release -p ide-debug --test session_elixir \
    -- --ignored --nocapture --test-threads=1
```

As in DBG-02, the test copies `fixtures/phoenix` and fetches its dependencies with
`HEX_OFFLINE=1` from the local Hex cache. It empties the asset watchers in the copy,
compiles it, and starts it through `RuntimeRun` with `ERL_AFLAGS=+D`. The IDE side is the
real `DebugSession`, bound to the run's `RuntimeSession`. Its `notify` callback stands in for
the UI's redraw request and timestamps it. A 60 Hz thread loads the snapshot each tick, as
a GPUI frame would. HTTP requests are plain `std::net` GETs of `/api/products`. Endpoints
are defined in ADR 0535. VM and host share the system clock.

## `debug.break` (budget: p95 ≤ 10 ms) and `debug.step` (budget: p95 ≤ 15 ms)

60 samples per run after 5 warm-up rounds. `debug.break`: from the hit at line 7 (`t_hit`)
to the redraw request for the snapshot that shows the stop. `debug.step`: from
`DebugSession::resume` at line 7 to the redraw request for the stop at line 9. This is a
CONTINUE to the next line's breakpoint, stepping over `Catalog.list_products/0`, until
DBG-04 adds step requests.

| Run | Load | break p50 | **break p95** | break max | step p50 | **step p95** | step max |
|---|---|---|---|---|---|---|---|
| 1 | 14.4 | 0.90 ms | **1.06 ms** | 4.34 ms | 1.36 ms | **4.28 ms** | 4.77 ms |
| 2 | 21.3 | 0.75 ms | **1.44 ms** | 3.01 ms | 1.13 ms | **3.05 ms** | 3.89 ms |
| 3 | 20.8 | 0.44 ms | **0.58 ms** | 0.72 ms | 0.73 ms | **0.92 ms** | 1.42 ms |
| **median** | | **0.75 ms** | **1.06 ms** | | **1.13 ms** | **3.05 ms** | |

Beside the budgets (medians of the three runs):

| What | p50 | p95 |
|---|---|---|
| Host share of `debug.break`: lane pop → in the model (decode + apply) | 0.042 ms | 0.055 ms |
| Redraw request after the model change | < 0.005 ms | < 0.005 ms |
| Step variant: a breakpoint scoped to the stopped process plus CONTINUE, pipelined ("step into" `Catalog.list_products/0`, ADR 0492's design for DBG-04) | 2.69 ms | 3.65 ms |
| **Frame-tick wait** (redraw request → the first 60 Hz tick whose snapshot shows the stop; not budgeted, ADR 0430) | 8.27 ms | 14.29 ms |

- Almost all of `debug.break` is in the VM and on the socket: the guard, the reader that
  renders previews, and the helper write. The spike measured 0.20–0.23 ms p50 from agent
  to client socket. The host adds about 0.04 ms.
- The frame-tick wait is uniform over a 16.7 ms period, as expected: p50 about half a
  frame. A GPUI app that redraws on `notify` instead of waiting for the next tick would
  remove most of it. That is DBG-10's measurement.
- An exploratory run at load 12 gave `debug.break` p95 0.50 ms and `debug.step` p95
  0.90 ms.

## Priority: a STOPPED during a ~2 MiB PROCESSES answer

The VM runs 20,532 processes (`spawn_idle 20000`). Each round sends `GET /api/products`,
which hits the breakpoint at line 7. After a staggered 0–4.5 ms it asks for
`PROCESSES(All, limit 100,000, budget 2,000,000 bytes)`: 13,051 rows, just under the
channel's 2 MiB frame limit. 30 rounds. A stop counts as overlapping when its `t_sent` is
before the answer was received (`take_reply_times`). For every overlapping stop the test
asserts that it was in the model before the answer was decoded.

| Run | Load | Overlapping stops | All in the model before the answer was decoded | Lead p50 / p95 | PROCESSES decode p50 / p95 |
|---|---|---|---|---|---|
| 1 | 14.4 | 27 / 30 | yes | 46.6 / 59.5 ms | 9.4 / 16.5 ms |
| 2 | 21.3 | 28 / 30 | yes | 45.4 / 62.9 ms | 8.1 / 10.6 ms |
| 3 | 20.8 | 29 / 30 | yes | 34.5 / 38.1 ms | 4.3 / 7.2 ms |

- The real helper's long phase is building the answer in its worker, 30–60 ms for 13k
  rows. A stop that arrives in that phase is written as soon as it arrives. A stop queued
  when the answer is ready is written first (`debug_first`). On the host the stop goes
  through the DEBUG lane, so neither waits for the bulk decode.
- The harder case is a stop already behind a 2 MiB frame on the wire. The fake helper in
  `tests/session.rs` covers it: there the stop was in the model 159–232 ms before a
  2 MiB answer finished decoding (debug build).

## Reconnect

The test sets four breakpoints: controller line 7 (verified), line 8 (moved to 9),
line 3 (unverified, `not_in_function`) and Catalog line 33 (verified). A request is
paused at line 7. The VM kills the helper's connection process, and a new helper connects
to a new `RuntimeListener`. Results:
- The paused request completes with 200: the engine resumed it.
- All four breakpoints are re-armed with `Rearm::Same`.
- The old handle is `Stale`; a new stop and resume work on the new link.
- Both modules' SOURCE checks are `Matches([])`.

Loss → re-armed took 137, 46 and 101 ms. Most of it is the VM-side wind-down and the new
helper's start.

## Tests that run everywhere

- `crates/ide-debug/tests/fuzz.rs` (proptest, 3,000 cases per property): arbitrary bytes,
  ETF-shaped garbage, mutated and truncated valid payloads, and payloads beyond every
  limit. Also deep nesting (10,000 levels), lengths of 2³²−1, and an oversized payload
  refused in < 5 ms without parsing.
- `crates/ide-debug/tests/session.rs` (fake helper on the real channel):
  - non-stop with three processes;
  - the 2 MiB answer;
  - 300 stops under a flood of 3,000 node events into a 4-item queue, none lost;
  - overtaken answers;
  - reconnect and stale handles, clear in flight, unavailable, busy, malformed events,
    the source check, and commands returning at once.
- `crates/ide-runtime/tests/host.rs`: the lane is lossless under DropNewest and keeps
  order, a full lane pushes back without loss, notify runs per item and at the end, and a
  dropped lane falls back to the queue.
