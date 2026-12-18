# 0332 — The floor is exec + GPUI init + one window + one frame of one line of text, with no IDE work

**Status:** accepted (lead, at merge); the `perf/e2e.toml` change below is for the lead to apply  
**Date:** 2026-12-18 · **Decided by:** implementing agent for P-05, under spec §13.0 · **Tickets:** P-05 (supersedes the floor definition of ADR 0110 / A-13)

## Context
A-13 defined the `ttw.s1` floor (`iridis --perf-floor FILE`) as a minimal window, plus the
session read, the file read and a one-screen highlight on a thread beside it. The floor
ended at the later of `ui.first_frame` and `floor.highlighted`. The highlight included
tree-sitter's ~100 ms query compile, so on a GPU the floor measured our compile rather than
the platform. `ttw.s1` ≈ 1.2× floor then looked good while the window sat waiting (P-05
ticket).

Spec §3 asks for the floor to be what the hardware and platform cannot avoid. Since ADR 0330,
the IDE work the old floor included costs under a millisecond: reading the file, parsing it
(~100 µs) and highlighting one screen (~55 µs). It belongs to the IDE's overhead over the
floor, not to the floor.

## Decision
- `iridis --perf-floor` does only this:
  - the process exec;
  - GPUI's platform init (`Application::new`, X11 or Wayland, the text system, the
    executor);
  - one 1360×860 window (the app's size) showing one line of text, `defmodule Floor do`;
  - that window's first frame.

  It marks `ui.app_init`, `ui.window_opened` and `ui.first_frame`, and reports its renderer
  (ADR 0331). There is no session read, no file and no highlighting. A `FILE` argument is
  accepted and ignored.
- The floor is launch → `ui.first_frame`.
- For compatibility with today's `perf/e2e.toml`, `floor.highlighted` is still marked, right
  at start, so `exit_after = ["ui.first_frame", "floor.highlighted"]` and
  `to = ["ui.first_frame", "floor.highlighted"]` resolve to the first frame. Once the TOML
  below is applied, that mark can go.
- The highlight-preparation thread in `main` (`iridis-queries`, ADR 0110) is removed. There
  is nothing left to prepare.

### Proposed `perf/e2e.toml` change (lead applies; protected path)
Replace the `ttw-floor` scenario and its metrics with:

```toml
# The floor (ADR 0332): exec + GPUI init + one window with one line of text + its first
# frame. No IDE work: no session, file, parse or highlight. `fixture` keeps the label the
# floor's history is filed under.
[[scenario]]
name = "ttw-floor"
description = "floor: exec + GPUI init + one window with one line of text + first frame"
package = "ide-ui"
bin = "iridis"
gui = true
args = ["--perf-floor"]
state = "cold"
fixture = "library"
runs = 10
warmup = 2
timeout_s = 60
exit_after = "ui.first_frame"

[[scenario.metric]]
name = "floor.ttw_s1"
from = "launch"
to = "ui.first_frame"

[[scenario.metric]]
name = "floor.exec"
from = "launch"
to = "process.start"

[[scenario.metric]]
name = "floor.ui"
from = "process.start"
to = "ui.first_frame"
```

Then, in the `launch-empty` scenario, give `launch.cold` the same floor (it is the closest
case to the floor: an empty folder up to the first frame):

```toml
[[scenario.metric]]
name = "launch.cold"
from = "launch"
to = "ui.first_frame"
floor = "floor.ttw_s1"
```

The `floor.highlight` metric is dropped. Its "after" value is 0, and it measured the old
compile. No budget refers to `floor.*`, so `perf/budgets.toml` is unchanged.

## Alternatives

| Option | Performance | Developer experience | UI polish |
|---|---|---|---|
| **A. Platform only: exec + init + window + one frame of one line (chosen)** | Measures what the stack cannot avoid; every millisecond above it is ours to justify | Simple; the same program on every renderer | n/a |
| B. Keep the old floor (window + session + file + highlight) | After ADR 0330 it is the same within ~1 ms, but it returns to hiding our work the next time something on that path grows | Familiar | n/a |
| C. An empty window (no text) | Lower by the text system's first glyphs (~1 ms), but no real window shows nothing | Simple | Unrealistic |
| D. A non-GPUI floor (raw Vulkan or X11 window) | Measures the OS and driver, not what we can reach with GPUI; useful for ADR 0333's analysis, not as the budget reference | A second program to maintain | n/a |

## Measurements (i7-11850H, Docker, Xvfb; p50 / p95 ms, n=40, interleaved base/new)

Old floor (base) → new floor, before ADR 0333's Xvfb fix:

| Renderer | `floor.ttw_s1` before | after |
|---|---:|---:|
| software (llvmpipe), warm | 102.9 / 150.7 | 100.2 / 142.6 |
| Intel ANV, warm shader cache | 128.9 / 159.4 | 54.1 / 71.9 |

On software, the old floor was bound by its window (~96 ms), not by the compile. On the GPU,
the old floor was the compile. docs/perf/p-05-startup.md has the final numbers.
