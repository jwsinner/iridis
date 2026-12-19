# 0472 — `s2f.app` in perf-e2e: the `IRIDIS_PERF_APP` driver, the `s2f-app-phoenix` scenario, and a proposed `s2f.app.ide` budget

**Status:** accepted by the lead at the C-10 merge (2026-12-19); scenario, budget and manifest text applied.
**Date:** 2026-12-18 · **Decided by:** implementing agent for C-10, under spec §13.0 · **Tickets:** C-10

## Context
C-10's acceptance is to measure save → the app reflects the change as `s2f.app` on the
Phoenix fixture. Spec §3.2 defines `s2f.app` as "Running Phoenix app or IEx session reflects
the change". Like every S2F metric it is split into IDE overhead and toolchain time
(ADR 0111). `Phase::AppReflected` (`save.app_reflected`) exists since ADR 0041 and maps to
`s2f.app`, but nothing marked it.

The harness cannot type. ADR 0275 solved this for `s2f.test` with an in-app driver.

In a Phoenix app the change is reloaded on the next request after the save, by
`Phoenix.CodeReloader`. In a browser, LiveReload sends that request when it sees the file
change. The fixture's `config/dev.exs` reads `PORT`.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. In-app driver: start the run, edit, save, make the request a browser's LiveReload would make, end at the frame that shows "reloaded" (chosen)** | Measures the real path: editor save → Phoenix compile in the running VM → Mix compile event → IDE state → frame | One env var, the same harness as `s2f.test` | — | The driver is app code (inert without the variable) |
| B. A headless browser with LiveReload in the scenario | Adds the LiveReload debounce and the browser's work, which are not the IDE's | Node/Chromium in the run image | — | Flaky, heavy |
| C. End at the HTTP response containing the change | That is the app, not the IDE: it never sees the IDE's frame | — | — | Does not measure what the user sees in the IDE |

## Decision
A.

1. **Markers** (appended, nothing renumbered):
   - `AppReloadRequested = 38` (`app.reload_requested`): the request the driver makes, or
     the `recompile` the Recompile action types;
   - `AppCompiled = 39` (`app.compiled`): the matching Mix compile event's arrival, on the
     listener thread (ADR 0470);
   - `AppResponseOk = 40` (`app.response_ok`): the response contains the edit;
   - `RunVmStarted = 41` (ADR 0473).

   `save.app_reflected` is marked after the frame that drew the session's *reloaded*
   badge. This is the second next-frame callback: GPUI runs next-frame callbacks before it
   draws, so one callback would fire before the change is drawn. The cost of being
   conservative is up to one frame interval.
2. **Driver `IRIDIS_PERF_APP=1`** (`crates/ide-ui/src/perf.rs`,
   `workspace_iterate.rs`). It runs once the folder is trusted, its toolchain is usable and
   the file is visible:
   - **Run:** `mix deps.get` through the job queue if `deps/` is missing, then the
     project's Run (`mix phx.server`, instrumented, as the Run button starts it);
   - **Wait:** HTTP 200 on `GET /products` (≤ 120 s), then Expert settled (≤ 60 s, as in
     ADR 0275) and 300 ms;
   - **Edit:** type the marker `c10x<pid>` and a space at the top of the opened template,
     then save;
   - **Request:** a driver thread watches the file. As soon as the edit is on disk it
     marks `app.reload_requested` and makes the request. In a browser, the request follows
     the file on disk (Phoenix's watcher, then LiveReload), not the IDE's `Saved` event. A
     first version waited for `Saved` on the UI thread and so counted one to three frame
     presents on Intel under Xvfb that are not on the user's path;
   - **End:** `app.compiled` comes from the session's own VM pid, and `save.app_reflected`
     from the frame.

   The window's inactive frame cap is off, as for the other drivers (ADR 0275).
3. **Scenario** (exact text for `perf/e2e.toml`, validated from a copy passed with
   `--scenarios-file`):

```toml
# ---- Save to app reflected (C-10, ADR 0472) ---------------------------------------------
# IRIDIS_PERF_APP=1: the app fetches deps if there are none, starts the project's run
# (`mix phx.server`), waits for HTTP 200 on GET /products and for Expert to settle, types a
# marker at the top of the opened template and saves it. Once the edit is on disk it makes
# the request a browser's live reload would make. Phoenix's code reloader compiles the
# template in the running VM and Mix broadcasts the compile; the app quits when the
# "reloaded" badge is drawn and the response has the marker. s2f.app.ide is the IDE's
# share; the compile is toolchain time (ADR 0111).
# Warm: the copy keeps _build and deps between runs; the warm-up run compiles dev.
[[scenario]]
name = "s2f-app-phoenix"
description = "save to app reflected: Phoenix code reloader after an edit to a HEEx template"
package = "ide-ui"
bin = "iridis"
gui = true
args = ["{project}", "{project}/lib/shop_web/controllers/product_html/index.html.heex"]
project = "fixtures/phoenix"
state = "warm"
env = { IRIDIS_TRUST_FOR_PERF = "1", IRIDIS_PERF_APP = "1", HEX_OFFLINE = "1", PORT = "4617" }
fixture = "phoenix"
runs = 10
warmup = 1
timeout_s = 300
exit_after = ["save.app_reflected", "app.response_ok"]

[[scenario.metric]]
name = "s2f.app"
from = "save.issued"
to = "save.app_reflected"
split = true
toolchain = [["app.reload_requested", "app.compiled"]]
requires_toolchain = true
```

4. **Budget** (exact text for `perf/budgets.toml`, after `s2f.test.ide`). It is
   provisional, like the other S2F budgets, until A-03 measures comparators on this metric:

```toml
# Save → the running app reflects the change, IDE overhead (C-10, ADR 0472): the save until
# the edit is on disk, then the Mix compile event's hop to the UI thread, the session's state
# and the frame that draws "reloaded"; the Phoenix compile in the running VM (after the
# request a browser's live reload makes) is toolchain time (ADR 0111). Measured by the
# perf-e2e scenario `s2f-app-phoenix`: p95 71 ms on Intel, 70 ms on software (load 7–25).
[[budget]]
metric = "s2f.app.ide"
fixture = "phoenix"
percentile = 95
unit = "ms"
threshold = 100.0
```

   `fixtures/manifest.toml`, fixture `phoenix`:

```toml
budgets = ["warm.first_run", "warm.yield.handover", "s2f.app.ide"]
```

## Consequences
- **Measured** (`docs/perf/c-10-iteration.md`; final binary, 10 runs per renderer, load
  7–25):
  - **Software:** `s2f.app` p50 173 ms, IDE p50 26 / p95 70 ms.
  - **Intel:** `s2f.app` p50 300 ms, IDE p50 60 / p95 71 ms.
  - **Toolchain:** the rest, the Phoenix compile in the VM: p50 147–245 ms under that load,
    120–134 ms at load 1–12.
  - **Restarts:** `vm.restart` was 0 in every run.
- **Network:** the scenario's warm-up needs `deps/`, which it fetches offline from the
  local Hex cache, plus the esbuild and tailwind binaries in `_build/`. The Phoenix
  watchers download those once if they are missing, so a perf machine needs them
  pre-seeded or one networked warm-up. This run had them pre-seeded.
- **IEx:** the IEx half of `s2f.app` (`recompile` → event) is measured by the gated test
  (9–25 ms on Elixir 1.20, 68–129 ms on 1.19). An IEx GUI scenario can reuse the driver with
  Run in IEx and the Recompile action. It is not added: the acceptance names the Phoenix
  fixture.
