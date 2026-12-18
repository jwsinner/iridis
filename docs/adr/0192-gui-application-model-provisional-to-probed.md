# 0192 — Application view: provisional model at once, probe beside Expert, re-probe on save, grouped by app

**Status:** accepted  
**Date:** 2026-12-18 · **Decided by:** implementing agent for the C-01 GUI lane, under spec §13.0 (lead agent reviews) · **Tickets:** C-02 (GUI part), groundwork for C-03

## Context
ide-mix provides the provisional model (`files::detect`, ADR 0132), the probe
(`probe::run`, ADR 0133) and the re-probe rules (`reprobe::trigger` and `Debouncer`, ADR
0134). ADR 0135 fixes the Application view's states and labels. The GUI showed none of it:
its Application view was a flat syntactic outline (Modules / Tests) with no apps. Open
questions: when the probe runs relative to the other trusted work, who owns the model, how
the tree uses it, and where re-probe triggers come from before the file watcher (B-03)
lands. Priorities: performance, developer experience, UI polish.

## Research
- **Costs on this machine** (Linux, Elixir 1.20.5 / OTP 29.2, `fixtures/library` and
  `fixtures/umbrella`): `files::detect` 0.6 ms. The probe took 478–510 ms wall: about 250 ms
  is VM start and Mix load, eval was 25–250 ms, and the probe module compiled about 250 ms on
  the first run and loaded from cache after that. Toolchain resolution takes about 200 ms
  before it.
- **What else runs after trust:** the ExUnit formatter compile (about 500 ms on the first
  run, cached after) and Expert (seconds). Expert's start is the long pole for `ttw.s3`. No
  TTW marker waits for the probe.
- **The probe's inputs** are the resolved trusted toolchain and the token. The pipeline
  thread has both the moment resolution ends, and the UI thread gets them one channel hop
  and one executor round later.
- **The tree:** the outline holds module entries with their file. `ProjectModel::app_for`
  maps a path to its innermost app, and `App::test_dirs` gives the test directories, so
  modules can be regrouped whenever either input changes without re-parsing anything.

## Alternatives

| When the probe runs | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **On the pipeline thread right after resolution, in parallel with the formatter and Expert** | Probed model ~0.5 s after resolution; one more short `elixir` beside the others (multi-core: no wait) | One code path for the first probe; the result comes through `Pipeline::model` like the others | Provisional → probed swap within a second | CPU contention on 1–2 core machines (measured in the perf runs, see Consequences) |
| After Expert is ready | No contention | — | Probed model seconds later | — |
| Requested by the UI after the toolchain event | ~1 frame later | A second path for the first probe | Same | — |

| Who owns the model | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **`ProjectServices` (beside the token and toolchain), sent to the view as `ServicesEvent::Model`** | Detection and probes off the UI thread | Trust, toolchain and model have one owner; revocation resets all three | — | — |
| The Application view | — | The view would need the token and toolchain | — | Presentation code holding trust |

| Re-probe sources now | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **Editor saves (`EditorsEvent::Saved`) through `reprobe::trigger` + `Debouncer` (250 ms); **Retry**; Refresh Project; the watcher feeds the same `file_changed` once B-03 is wired** | Nothing polled | One entry point for every source | Saving `mix.exs` updates the view within a second | Changes made outside the IDE wait for the watcher |
| Poll trigger files' mtimes on focus | One `stat` per trigger file per focus | A second mechanism to remove later | — | — |

## Decision
- `ProjectServices::open` reads `files::detect(root)` on the background executor for every
  folder, trusted or not, and emits it at once (`ServicesEvent::Model { probing }`). For a
  trusted root with `mix.exs` the pipeline thread starts the probe right after resolution, on
  its own thread. An unusable toolchain answers `ProbeError::NoElixir`. The answer replaces
  the model: probed, or `provisional.into_file_mode(err)`. A probe that ends after
  revocation is dropped.
- The probe cache is `<IRIDIS_DATA_DIR>/cache/probe` when the override is set, else
  ide-mix's per-user default, so tests and perf runs keep their own.
- Re-probes: `ProjectServices::file_changed(path)` applies `reprobe::trigger`.
  `Debouncer::default()` coalesces (one run at a time, one more if triggered during a run).
  Each run re-reads the provisional model, resolves the toolchain again if the trigger was a
  toolchain declaration, then probes. **Retry** probes now. `mix.exs` removed: file mode
  with candidates.
- The Application view (`outline::OutlineView::set_project`) groups modules by app, then
  Modules / Tests, from the model's app directories and test paths. Modules outside every app
  go under "Other files". A single app opens expanded and an umbrella's apps start
  collapsed. Expansion is captured and restored by app directory and module name across
  model swaps and outline rebuilds, so provisional → probed does not collapse the tree.
  Without apps (no model yet, or no `mix.exs`) it keeps the flat grouping.
- State line under the header (ADR 0135): "Provisional · read from files", a spinner with
  "Reading project with Mix…" only after 150 ms (one timer, no polling), "Mix · `<env>`",
  "No mix.exs in this folder." with **Open `<candidate>`** links, or the probe's error with
  **Show details** (dialog: message, raw output in monospace, **Copy**, **Retry**). Apps
  whose name, paths or dependencies were guessed carry a muted "guessed" marker with a
  tooltip saying which.

## Reasoning
Performance: detection is 0.6 ms off the UI thread, and the view only regroups existing
entries (no parse). The probe overlaps work that takes longer (Expert), and nothing polls.
Developer experience: trust, toolchain and model share an owner, so one revoke resets them
all. Every trigger source goes through one call, and the grouping is unit-tested without a
window. UI polish: apps appear within a frame of opening, the swap to the probed model is
silent (expansion kept, a fast probe never flashes a spinner), and failures stay in the
view with their output and a retry.

Deviation from ADR 0134: a `Toolchain` trigger resolves the toolchain again and re-probes,
but does not restart Expert. Expert keeps the toolchain it started with until the folder is
reopened (Refresh Project), because restarting the language server on every
`.tool-versions` edit costs seconds and C-04 owns its lifecycle.

## Consequences
- Trusted opens run one more short `elixir` process. Perf runs (`IRIDIS_TRUST_FOR_PERF`)
  include it. The before/after numbers are in the GUI-lane report and
  `docs/perf/c-01-gui.md`.
- Changes made outside the IDE re-probe only once the file watcher (B-03 GUI) calls
  `file_changed`. Until then: save in the editor, Retry, or Refresh Project.
- C-03 builds on this tree: supervision trees, and macro-generated entries from Expert.
- Request for ide-mix: a cancel handle for `probe::run`, so a revoke or a newer trigger can
  stop a running probe instead of letting its 30 s timeout bound it.

## How to overrule
Probe after Expert: move the probe spawn in `services::Pipeline::start` behind the
`expert` send. Flat grouping: have `OutlineView::regroup` ignore the model's apps.
