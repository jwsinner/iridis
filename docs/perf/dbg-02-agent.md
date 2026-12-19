# DBG-02 — Debug agent core: measurements

Ticket DBG-02, ADRs 0520–0526. Engine: `helper/src/iridis_dbg*.erl`; protocol:
`docs/debug-protocol.md`; gated test: `crates/ide-runtime/tests/debug_elixir.rs`.

**Machine:** the Linux development machine (16 hardware threads), shared with other agents.
Each table gives the load average. **Cells:** Elixir 1.20.5 / OTP 29.2 for the debugger;
Elixir 1.19.7 / OTP 27.3.4.21 and Elixir 1.20.5 / OTP 28.5.0.10 for the "no debugger"
checks. Helper beams compiled with OTP 27 (`cargo xtask helper`).

## How it is measured

```sh
. ~/.local/iridis-toolchains/env.sh
IRIDIS_ELIXIR_TESTS=1 cargo test -p ide-runtime --test debug_elixir -- --ignored --nocapture --test-threads=1
```

The test copies `fixtures/phoenix`, fetches its dependencies with `HEX_OFFLINE=1` from the
local Hex cache, empties the esbuild/tailwind watchers in the copy, compiles it, and starts
it through `RuntimeRun` (helper injected, `ERL_AFLAGS=+D`) with
`mix run --no-start --no-halt tests/support/dbg_lab.exs`. The IDE side is the real host
channel (`RuntimeClient::debug_request`, `RuntimeSession::take_debug_events`); HTTP requests
are plain `std::net` GETs.

## `debug.instrument` (budget: p95 ≤ 100 ms, ADR 0494)

Arming a breakpoint in a module that is not instrumented yet: BREAKPOINT_SET leaves the
host → its answer is decoded (the answer carries the resolution, so it is the same
endpoint as BREAKPOINT_RESOLVED in the budget text). Targets: the first `def` line of each
of the fixture's 11 project modules in `lib/`, 5 rounds; each set is followed by a clear,
which restores the disk code, so every set instruments afresh (55 samples a run).
Test run alone (`--test-threads=1`):

| Run | Load | p50 | **p95** | max | agent-side p50 / p95 | resolved |
|---|---|---|---|---|---|---|
| 1 | 17.1 | 10.8 ms | **45.9 ms** | 53.2 ms | 8.6 / 45.0 ms | 55 / 55 |
| 2 | 17.0 | 10.0 ms | **42.6 ms** | 47.1 ms | 8.7 / 41.4 ms | 55 / 55 |
| 3 | 14.6 | 9.3 ms | **41.7 ms** | 44.2 ms | 7.1 / 40.5 ms | 55 / 55 |
| **median** | | **10.0 ms** | **42.6 ms** | 47.1 ms | | |

Earlier runs at load 5–7: p50 7.2–7.4 ms, p95 42.0–43.0 ms. One run with the core
scenario test running beside it in the same binary (`--test-threads=2`, load 12): p50
23.8 ms, p95 95.2 ms, max 118 ms. The budget holds with ~2.3× headroom when measured alone;
under contention the p95 approaches it.

Where the time goes (`ShopWeb.CoreComponents`, the largest module, 21 KB instrumented,
load 22): `compile` 91 ms of 98 ms; reading the chunk 1.4 ms; `load` 5.2 ms; line table
1.6 ms; `erl_debugger:breakpoints/1` 0.02 ms. `ShopWeb.ProductController`: 25 ms in total
(compile 19 ms). The compile is the OTP compiler's own (`v3_core` 2.5 ms, `sys_coverage`
1.1 ms, `compile:forms` from Core the rest); no compiler option tried (`no_type_opt`,
`no_bsm_opt`, `no_recv_opt`, `no_module_opt`) made it faster.

## Break latency (informational; `debug.break` is DBG-03's)

Hit (the guard's `os:system_time`) → STOPPED decoded by the host test thread, which polls
every 2 ms; includes the reader's stack copy and `inspect` previews. Over 4 runs of the
scenario (7 stops each, load 5–7): 0.27–3.1 ms; the first stop in a fresh VM 2.6–3.1 ms,
later ones mostly 0.5–1.1 ms. Well inside the 10 ms budget before DBG-03's decoding.

## The scenario (acceptance)

`breakpoints_stops_and_lifecycle_on_phoenix`, passing in 4 of 4 runs on the OTP 29 cell:

| Check | Result |
|---|---|
| Breakpoint `ProductController` line 7, hit by `GET /api/products` | stops that request's process; top frame `index/2`, file `…/product_controller.ex`, variables exactly `_params = %{}`, `conn = %Plug.Conn{…}`; second frame `action/2`; only the top frame carries variables |
| Lines 8 (blank) and 3 (between functions) | `moved` to 9; `unverified`, `not_in_function` |
| 20 concurrent `GET /products/new` while paused | all 200 |
| PAUSED | exactly that process |
| FRAMES for frame 2 | that frame's variables |
| Continue → stop at line 9 | variables exactly `_params`, `conn`, `products` (`[%Shop.Catalog.Product{… "Keyboard" …}, …]`) |
| Continue | the request returns 200 |
| Clear the last breakpoint in the module | `restored`, loaded MD5 = disk MD5 |
| Set again while a process is paused in the (now old) instrumented code | `pending` + INSTRUMENT_PENDING naming that pid; after continue the request returns 200 (not killed) and BREAKPOINT_RESOLVED `verified` arrives; the next request stops |
| `Shop.Catalog` line 33 scoped to `{name, "Elixir.Shop.Catalog"}`, `GET /products/:id` | stops in `-get_product!/1-fun-0-/2` in the Agent's process (`registered_name` `Elixir.Shop.Catalog`), variables `&1`, `id`; the request process passed line 33 unpaused (one paused process, `filtered` rose); an unrelated request is served; continue → 200 |
| Detach with two paused requests | `resumed => 2`, both 200, the node keeps serving, the controller's disk code is back |
| A second process registering as `erl_debugger` | `{error, already_exists}`, `erl_debugger:whereis()` = our guard |
| Another tool holds the slot | DEBUG_INFO → DEBUGGER_BUSY with that holder's pid; after it releases, a fresh session starts with no breakpoints |

`no_debugger_without_otp29_and_plus_d` (every cell, a VM without `+D`): capability bit 6
absent, DEBUG_INFO → UNKNOWN_METHOD, INFO still answers.

## Old OTP

On the OTP 27 and OTP 28 cells the debug test passes (no debugger offered), and the
helper's existing gated suites run unchanged: `helper_elixir` 13 passed, `phase_e` 8,
`reload_elixir` 1 — the same on OTP 29. The import audit
(`helper_never_imports_distribution_or_cookie_functions`) passes: the debug modules import
no atom-making BIF.

## Not measured here

- `debug.idle_overhead` (DBG-09). Nothing runs before the first DEBUG request; the debug
  modules are loaded at boot (6 beams, 48 KB) but idle.
- macOS and Windows (founder steps in `docs/demo/README-macos.md` and `README-windows.md`).
