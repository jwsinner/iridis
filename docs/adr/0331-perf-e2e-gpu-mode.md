# 0331 — perf-e2e on a real GPU: `--gpu software|intel|system`, `--shader-cache warm|cold`, the renderer recorded and checked

**Status:** accepted (lead, at merge)  
**Date:** 2026-12-18 · **Decided by:** implementing agent for P-05, under spec §13.0 · **Tickets:** P-05

## Context
Every GUI number so far came from Mesa's software Vulkan driver (lavapipe) under Xvfb. On
lavapipe, creating the window takes ~94 ms, which hid that the UI then waited ~50 ms more for
the highlight query compile (P-05 ticket). On the laptop's Intel UHD iGPU (Mesa ANV) the
window is ready at ~45 ms, so our own work shows. The harness needs to measure both, and each
number needs to say which renderer it came from.

On a hardware driver, the first launch after a driver or app update compiles every pipeline;
later launches read Mesa's on-disk shader cache. The two cases differ by ~170 ms (below), so
both must be measurable and the cache state chosen on purpose, not inherited from the host.

## Decision
- `cargo xtask perf-e2e --gpu software|intel|system` (Linux). `software` is the default
  (`VK_ICD_FILENAMES` → `lvp_icd.json`): numbers stay comparable across hosts and containers,
  and the budgets keep their meaning. `intel` selects ANV (`intel_icd.json`). It checks that a
  `/dev/dri/renderD*` node exists, with a hint for Docker (`--device /dev/dri`, the `render`
  and `video` groups). Under the harness's own Xvfb, which has no DRI3, it sets
  `MESA_VK_WSI_DEBUG=sw` so that ANV presents through a CPU copy. `system` leaves the choice
  to the Vulkan loader.
- `--shader-cache warm|cold`. `MESA_SHADER_CACHE_DIR` is a directory per renderer under the
  scenario's work dir, never the user's cache. `warm` (default) empties it before the first
  (warm-up) run, which fills it. `cold` empties it before every run.
- **The app reports what it drew with.** On the first frame, ide-ui writes
  `window.gpu_specs()` (device, driver, driver info, `(software)` when emulated) into the
  trace's `otherData.renderer` (`ide_perf::trace::set_renderer`). The harness reads it back.
  If the adapter does not match the request (e.g. `--gpu intel`, but the loader fell back to
  lavapipe), it fails the scenario. It records the adapter per scenario
  (`ScenarioResult.renderer`) and the request in `machine.renderer` (e.g.
  `intel (warm shader cache)`).
- **GPU runs are not budget evidence.** `perf ratchet` proposes budgets only from Linux
  result files whose renderer is software (or unrecorded, i.e. older files). The reference
  runner renders in software, and a GPU run beating the budget says nothing about it.
- **The floor is measured the same way.** `--perf-floor` reports its renderer too, so the
  floor and the scenario it bounds always come from the same renderer.

## Alternatives

| Option | Performance | Developer experience | UI polish |
|---|---|---|---|
| **A. Flags on perf-e2e, renderer recorded and checked (chosen)** | Measures the user's case (GPU) and the comparable case (software) with the same scenarios | One flag; a wrong adapter fails loudly instead of producing a plausible number | n/a |
| B. GPU-only harness | Matches users, but numbers depend on the host GPU and driver; budgets would drift with the machine | Every container run needs `/dev/dri` | n/a |
| C. Software only (status quo) | Hides our own critical path behind ~50 ms of software rasterisation (the P-05 compile went unseen for this reason) | Simple | n/a |
| D. Separate GPU scenarios in `perf/e2e.toml` | Same as A | Duplicated scenarios; protected file; renderer still unrecorded | n/a |

## Measurements (i7-11850H, Intel UHD, Mesa 25.2.8, Docker, Xvfb; floor, p50/p95 ms, n=40)

| Renderer | `floor.ttw_s1` |
|---|---:|
| software (llvmpipe), warm | 100.2 / 142.6 |
| Intel ANV, warm shader cache | 54.1 / 71.9 |
| Intel ANV, cold shader cache | 225.0 / 319.7 |

(Taken before ADR 0333 removed Xvfb's per-run reset wait. docs/perf/p-05-startup.md has the
final numbers.) A cold cache costs ~170 ms of ANV pipeline compilation. Users hit it once per
driver or app update. The warm number is the everyday launch.
