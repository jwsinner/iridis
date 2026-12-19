# 0505 — `macro.expand` budget: pause to panel, p95 ≤ 150 ms on the library fixture

**Status:** accepted; the lead applied the `macro.expand` budget and listed it on the `library` fixture at the C-18 merge (2026-12-19). Superseded by ADR 0583 (C-18b: no pause, key to confirmed panel).
**Date:** 2026-12-19 · **Decided by:** the C-18 agent · **Tickets:** C-18

## Context
C-18 asks for a `macro.expand` budget: how long after the user stops typing the panel
shows the new expansion. It is also the number that tells whether "live" holds. The user
waits for three things:
- the debounce, a fixed 200 ms (ADR 0504);
- the request: host to scratch VM, compile and expand, two prints, and the host's mapping
  and highlighting parse;
- applying the result in the UI and drawing the frame.

## Measurement
- **The `IRIDIS_PERF_MACRO` driver** (`crates/ide-ui/src/macro_ui/driver.rs`), release build:
  - opens `<file>:<line>:<col>`, opens the panel, and waits for the first painted expansion;
  - then types `IRIDIS_PERF_MACRO_TYPE` and removes it again, `IRIDIS_PERF_MACRO_EDITS`
    times, through `Window::dispatch_keystroke` (the real input path);
  - per edit it records the key, the moment the pause ended (`fired`), the result applied,
    and the frame after it drawn (`painted`, two `on_next_frame` hops);
  - it writes JSON (`IRIDIS_PERF_MACRO_OUT`) and logs `macro driver: done`.
- **`pause_to_panel`** = `painted − fired`. It leaves out the fixed 200 ms, which
  `key_to_panel` includes.
- **The gated tests** (`crates/ide-runtime/tests/macro_elixir.rs`) measure the service
  alone: request to decoded reply, with the VM's own share (`vm`).

## Results (2026-12-19, 16 cores, load average 12–18 from other lanes)
GUI, llvmpipe under Xvfb (each frame wait ~48 ms there), 21 edits each:

| Scenario | pause_to_panel p50 / p95 / max (ms) | applied p95 | key_to_panel p95 | first expansion (VM boot) |
|---|---:|---:|---:|---:|
| library `macros.ex:14:32`, edit `defconst`'s quote | 108.0 / 110.3 / 111.8 | 47.7 | 309.9 | 883 ms (798) |
| phoenix `shop_web.ex:21:22`, edit `controller/0`'s quote | 102.1 / 111.4 / 139.8 | 46.0 | 311.2 | 1,627 ms (1,480) |

Service alone (debug test build, 20 edits, three back-to-back runs):

| Case | p95 (ms), quiet → loaded |
|---|---:|
| library authoring edit → expansion | 14.7 → 70.6 (VM 10.7 → 56.3) |
| phoenix authoring edit → expansion | 16.8 → 63.0 |
| `use ShopWeb, :controller`, call site | 18.7 → 94.6 |
| `embedded_schema`, call site | 12.5 → 34.2 |
| VM boot | 0.69 → 3.2 s |

The loaded numbers are from a run that started during a burst from other lanes. On this
machine the GUI number is mostly frame pacing: about 15 ms of service work, 20–48 ms to
apply, and two software-rendered frames. On a GPU at 60 Hz the same work would land
under ~70 ms.

## Decision
Budget `macro.expand` as `pause_to_panel` p95 on the `library` fixture, ≤ 150 ms. That is
about 35 % above today's Xvfb p95. It still fails a 2× regression in the service (e.g. a
cold VM per request, or re-reading the formatter config per request), and it leaves
`key_to_panel` p95 under 350 ms. The fixture must be compiled (`mix compile`) before the
run, as ADR 0500 expands against `_build`. Exact text for `perf/budgets.toml`:

```toml
# Live macro expansion (C-18, ADRs 0500-0505): from the end of the 200 ms typing pause to
# the frame showing the new expansion, editing a macro's quote body (authoring mode) in a
# warm scratch VM. Measured by the IRIDIS_PERF_MACRO driver (`pause_to_panel_ms`), release
# build, with the fixture compiled:
#   IRIDIS_TRUST_FOR_PERF=1 IRIDIS_PERF_MACRO=lib/sample_bank/macros.ex:14:32
#   IRIDIS_PERF_MACRO_TYPE=- IRIDIS_PERF_MACRO_EDITS=21 iridis fixtures/library
# 2026-12-19, llvmpipe under Xvfb, load ~15: p95 110.3 ms (phoenix shop_web.ex 111.4 ms).
[[budget]]
metric = "macro.expand"
fixture = "library"
percentile = 95
unit = "ms"
threshold = 150.0
```

`edit.input` needs no new number: the panel adds one `Instant::now()` per edit while open
and nothing while closed (ADR 0504).

## Consequences
- Until a perf-e2e scenario runs the driver, the number is recorded by hand from the
  driver's JSON, like `terminal.flood.ui_lateness`.
- VM boot (0.7–1.5 s quiet) is not budgeted. It happens once per window, on the first
  open of the panel, behind a "Starting the scratch VM" spinner.
