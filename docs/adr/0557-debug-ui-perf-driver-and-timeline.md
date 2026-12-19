# 0557 — Debugger UI performance: the `IRIDIS_PERF_DEBUG` driver, the frame timeline, proposed perf-e2e scenarios

**Status:** accepted; the lead applied the `perf/e2e.toml` scenarios `debug-break-phoenix` and `debug-step-phoenix` at the DBG-10 merge (2026-12-19).
**Date:** 2026-12-19 · **Decided by:** implementing agent for DBG-10, under spec §13.0 · **Tickets:** DBG-10 · **Related:** ADRs 0532, 0535, 0565, `docs/perf/dbg-10-ui.md`

## Context
- DBG-10's acceptance asks for three things:
  - the UI thread never waits on the VM, shown by a frame timeline under load;
  - perf-e2e measures `debug.break` and `debug.step`, with exact `perf/e2e.toml` text for
    the lead;
  - `edit.input` does not regress.
- DBG-03 and DBG-04 budget the engine and session share of `debug.break` and `debug.step`
  in gated tests (ADRs 0535, 0565). That share runs from the VM's hit to the snapshot
  being published. It does not include the UI: taking the snapshot in, drawing, and
  presenting.

## Research
- perf-e2e (ADR 0158) starts the release binary under Xvfb. It ends the run at an
  `exit_after` phase and reads the phase marks. A metric spans `from` → `to`.
- The VM's `t_hit` is `os:system_time(nanosecond)`. The IDE maps it to its own monotonic
  clock (the same host), so `debug.hit` can be marked in the past with `mark_at`.
- A frame is presented after its draw. `on_next_frame` called inside the frame callback
  that follows the stop runs after the next frame, so two hops mean "the frame that shows
  the stop has been presented". This is the same rule `ttw.s1` uses.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. An in-app driver (`IRIDIS_PERF_DEBUG`) that sets the breakpoint, starts Debug, makes the request, and marks hit → shown; a timeline mode that records every frame under a stop storm and request loops** | Measures the real path, including the frame | One env var; perf-e2e needs no new runner code | — | Driver code in the binary (off unless the env var is set) |
| B. An external driver (xdotool plus HTTP) | Same path | Fragile: coordinates, timing | — | No reliable "shown" mark |
| C. Measure only in the gated session test | Misses the UI share | — | — | The acceptance asks for the UI |

## Decision
- **A.** `debug_ui::perf` and `workspace_glue::debug_perf_*`:
  - **Modes:**
    - `IRIDIS_PERF_DEBUG=1` (or `break`): once the folder is trusted and `ttw.s1` is
      reached, set the breakpoint (`IRIDIS_PERF_DEBUG_BP`, default
      `lib/shop_web/controllers/product_controller.ex:7`) and start Debug. Run
      `mix deps.get` offline first if the copy has no `deps/`.
    - Then wait until the breakpoint is armed. One warm-up request is sent if it stays
      Pending (the module loads on first use).
    - Then `GET /products` on `PORT`. Mark `debug.hit` at the VM's hit and
      `debug.break_shown` two frames after the stop reaches the UI thread. Then resume.
    - `step`: the same, then at the first stop mark `debug.step_sent` and send Step Over.
      `debug.step_shown` is marked two frames after the next stop of that process.
    - `hold`: one stop, left paused (screenshots).
    - `timeline:<out.json>`: after the first stop, record every frame's time with a redraw
      each frame. Then a **storm** of `IRIDIS_PERF_DEBUG_STORM` (200) concurrent paused
      requests, resumed as they are shown, with a 60 s cap. Then
      `IRIDIS_PERF_DEBUG_THREADS` (8) request loops for `IRIDIS_PERF_DEBUG_SECS` (10) s,
      each stop resumed when shown.
    - The timeline JSON records:
      - frame gaps (p50/p95/p99/max, over 33/50/100 ms);
      - hit → UI thread and hit → shown per stop;
      - the UI thread's time to take in each snapshot (`snapshot_handle_us`);
      - the storm's peak paused count and its "all paused → shown" time.
  - **Phases** in `ide-perf`: `debug.hit` (42), `debug.break_shown` (43),
    `debug.step_sent` (44), `debug.step_shown` (45).
- **Proposed `perf/e2e.toml` text** (for the lead; this ticket does not edit `perf/`):

```toml
# ---- Debugger: a breakpoint hit, shown (DBG-10, ADR 0557) --------------------------------
# IRIDIS_PERF_DEBUG=1: once the folder is trusted and the window is up, the app sets a
# breakpoint at lib/shop_web/controllers/product_controller.ex:7 (ProductController.index/2),
# starts Debug (`mix phx.server` under the helper with +D; `mix deps.get` offline first if
# the copy has no deps/), waits until the breakpoint is armed, then makes one GET /products.
# debug.hit is the VM's hit time (the engine's t_hit, mapped to the IDE's clock);
# debug.break_shown is the end of the second frame after the stop reached the UI thread,
# so the frame showing it (panel, execution line, inline values) was presented. Includes
# the platform's frame waits (two under Xvfb); the decode share is budgeted as debug.break
# by the gated session test (ADR 0535). Warm: the copy keeps deps and _build between runs.
# Needs Elixir with OTP 29+ on PATH (skipped with a note otherwise).
[[scenario]]
name = "debug-break-phoenix"
description = "breakpoint hit to the frame showing it: Debug on phoenix, a breakpoint in ProductController.index/2, one GET /products"
package = "ide-ui"
bin = "iridis"
gui = true
args = ["{project}", "{project}/lib/shop_web/controllers/product_controller.ex"]
project = "fixtures/phoenix"
state = "warm"
env = { IRIDIS_TRUST_FOR_PERF = "1", IRIDIS_PERF_DEBUG = "1", HEX_OFFLINE = "1", PORT = "4618" }
fixture = "phoenix"
runs = 7
warmup = 1
timeout_s = 300
exit_after = "debug.break_shown"

[[scenario.metric]]
name = "debug.break_shown"
from = "debug.hit"
to = "debug.break_shown"
requires_toolchain = true

# ---- Debugger: a step over, shown (DBG-10 on DBG-04, ADR 0557) ----------------------------
# IRIDIS_PERF_DEBUG=step: as debug-break-phoenix, then at the first stop (line 7) the app
# sends Step Over; debug.step_sent is when the UI sent it, debug.step_shown the end of the
# second frame after the next stop (line 9) reached the UI thread, so the frame showing it
# was presented. Includes the platform's frame waits (two under Xvfb); the engine's share
# is budgeted as debug.step by the gated session test (ADR 0565).
# Needs Elixir with OTP 29+ on PATH (skipped with a note otherwise).
[[scenario]]
name = "debug-step-phoenix"
description = "Step Over to the frame showing the next stop: Debug on phoenix, a breakpoint in ProductController.index/2, one GET /products, one step"
package = "ide-ui"
bin = "iridis"
gui = true
args = ["{project}", "{project}/lib/shop_web/controllers/product_controller.ex"]
project = "fixtures/phoenix"
state = "warm"
env = { IRIDIS_TRUST_FOR_PERF = "1", IRIDIS_PERF_DEBUG = "step", HEX_OFFLINE = "1", PORT = "4619" }
fixture = "phoenix"
runs = 7
warmup = 1
timeout_s = 300
exit_after = "debug.step_shown"

[[scenario.metric]]
name = "debug.step_shown"
from = "debug.step_sent"
to = "debug.step_shown"
requires_toolchain = true
```

- Under the driver the window opts out of GPUI's inactive-window frame cap, as the edit
  and save drivers do (`main.rs`). Xvfb without a window manager never activates the
  window, and a user who is stepping is looking at an active one.
- **No new budget.** These metrics include two frame waits (16.7 ms each at 60 Hz), which
  a budget would mostly measure. The engine share stays budgeted as
  `debug.break` and `debug.step` (ADRs 0535, 0565). After a few CI runs on real GPUs, the
  lead can add a `debug.break_shown` budget at about 2 frames + 10 ms.
- Measurements are in `docs/perf/dbg-10-ui.md`.

## How to overrule
- Drop the scenarios from the proposal. The driver costs nothing unless
  `IRIDIS_PERF_DEBUG` is set.
- To budget the metrics, add `[[budget]]` entries for `debug.break_shown` and
  `debug.step_shown`.
