# 0392 — How a worker's result reaches the UI thread in GPUI 0.3.0, and what GPUI costs on the software renderer

**Status:** accepted
**Date:** 2026-12-18 · **Decided by:** implementing agent for P-07, under spec §13.0 · **Tickets:** P-07

## Context
P-07 asked whether the runtime refresh's apply waits for the next frame, and whether the
wake-up from a worker can avoid that. It also asked for GPUI's share of the tail on the
software renderer to be recorded with evidence, as ADR 0333 did for startup. Sources read:
`gpui` 0.3.0 (`window.rs`, `app.rs`, `executor.rs`), `gpui_platform_linux` 0.3.0
(`dispatcher.rs`, `x11/client.rs`, `wayland/window.rs`), `gpui_platform_windows` 0.3.0
(`dispatcher.rs`, `platform.rs`), `gpui_platform_apple` / `gpui_platform_macos` 0.3.0
(`dispatcher.rs`, `display_link.rs`), `gpui_util::measure`.

## Findings

### The hand-off does not wait for a frame, on any platform
Every result in the IDE comes back the same way: a `cx.spawn` task awaits a
`background_spawn` task or an `async_channel`. When the worker finishes it wakes the
foreground task, and the waker calls `PlatformDispatcher::dispatch_on_main_thread`:

| Platform | Main-thread dispatch | Frames |
|---|---|---|
| Linux X11 and Wayland | a priority queue plus a `calloop` ping on the main event loop (`PriorityQueueCalloopSender::send` → `Ping::ping`) | X11: a `calloop` timer per window at the display's refresh rate (`start_refresh_loop`); Wayland: the compositor's frame callback |
| Windows | a priority queue plus `PostMessageW(WM_GPUI_TASK_DISPATCHED_ON_MAIN_THREAD)` | `WM_PAINT` / the vsync thread |
| macOS | `DispatchQueue::main().exec_async_f` (GCD main queue) | `CADisplayLink` (macOS 14+) or the shared `CVDisplayLink` registry, delivered through a main-queue dispatch source |

The runnable is a separate event source from the frame source on every platform, so it
runs as soon as the main thread is free. It waits only for whatever is running: in
practice a frame in flight (draw, then present). GPUI cannot preempt a frame, and nothing
in its API runs a closure "between" draw and present. `Priority::High`
(`spawn_with_priority`) only orders runnables that are already queued, and it does not
order them against a frame. There is nothing to change in how we wake the UI.

### The wait, measured (llvmpipe, `runtime-otp-lab-10k`, `IRIDIS_PERF_DIAG=1` and `GPUI_MEASUREMENTS=1`)
Per run, the app printed when each refresh part was queued, ran, finished on the worker,
reached the UI thread and was applied. It also printed when each frame started (the
workspace's `render`) and finished painting (a zero-size `canvas` painted last). GPUI
printed each frame's duration (`gpui_util::measure("frame duration")`). The pipe reader
stamped those lines on arrival. Before = main plus the diagnostics only. Four rounds on
llvmpipe and one on Intel, 11 runs each (the warm-up included):

- A worker's result reached the UI thread **0.01–0.10 ms** after the worker finished,
  unless a frame was in flight. Then it waited for that frame to end. On llvmpipe that
  happened in **12 of 44** full refreshes (2.0–7.1 ms). On Intel it happened in 6 of 11
  (3.5–15.4 ms). It happened in **no** incremental refresh.
- Every such frame was ours to avoid. Each was requested by the "Waiting for :otp_lab"
  redraw that `RuntimeService` issued right before `Ready` started the full refresh. Frames
  started inside 30 of 88 refresh spans on llvmpipe. ADR 0390 removes that redraw. After:
  **0 of 110** spans in five llvmpipe rounds. On Intel, 1 of 22 spans had a frame, drawn
  by another view, with a 21 ms wait.
- The apply itself (UI got it → applied: two `Arc` moves and the old model's drop) took
  **≤ 0.04 ms**.
- The incremental tail that ADR 0346 saw (24.1 ms p95) is therefore not the UI thread. It
  is the worker waiting for the VM. At load 30–39 the incremental worker's p95 reached
  29 ms on main + ADR 0390 (ADRs 0394 and 0395 address this).

### What a frame costs on the software renderer, and whose it is
Same runs, 1440×900 window, the RUNTIME view showing the tree (~110 frames per round):

| Part of a frame | median | p90 | max | Whose |
|---|---:|---:|---:|---|
| `render` → painted (every view's element tree, layout, text shaping, scene) | 1.4–1.5 ms | 2.4–2.5 | 5.4 | ours + GPUI |
| painted → frame end (scene submit, lavapipe raster, present through Xvfb) | 3.3–3.4 ms | 8–17 | 32 | GPUI / wgpu / Mesa |
| the RUNTIME view's visible tree rows (24 rows, `uniform_list`) | 0.09 ms | | | ours |

On the Intel GPU with `MESA_VK_WSI_DEBUG=sw` (the harness's only option under Xvfb, ADR
0331), painted → end was **5.7–6.9 ms** median, 17–23 ms p90. The sw WSI path copies the
image back from the GPU and puts it to Xvfb. That is why `main` missed `full` at p95 on
Intel in the interleaved rounds (27–28 ms): the same avoidable frame cost more there.

So two thirds or more of a software frame is raster and present, and they block the main
thread. In the 1.5 ms of CPU-side work, our views are a small part. The RUNTIME view is
already virtualized, and its rows cost ~4 µs each.

### Xvfb paces frames at 48 ms
Frames started at multiples of ~48 ms. GPUI's X11 client derives its refresh timer from
the RandR mode (`mode_refresh_rate`), and Xvfb reports ~20.8 Hz for 1440×900. That explains
the constant ~48 ms between the first frame and `.drawn` (the second `on_next_frame`) on
both renderers. ADR 0346 put that gap down to "presentation", but it is pacing; neither the
view nor the present causes it. On a 60 Hz desktop the same gap is ≤ 16.7 ms.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. Keep the hand-off (`cx.spawn` + `background_spawn`); make the apply a pointer swap; never start a frame of our own while a refresh is in flight (ADR 0390)** | The wait is gone when nothing else draws; the apply takes ≤ 0.04 ms | Nothing new to learn | — | Frames from other views (status bar, editor) can still land in a refresh |
| B. Publish the models from the worker (`ArcSwap` / atomic pointer); the view reads the newest at render | The "applied" mark moves to the worker, but the frame that shows the models still waits for the frame in flight and for the next tick | A second synchronisation scheme for views | — | **The metric would improve and the user would see nothing new: rejected as gaming the budget** |
| C. A high-priority foreground spawn | Orders queued runnables only; does nothing about a frame in flight | — | — | — |
| D. Patch GPUI to apply runnables between draw and present | Saves at most the present (~2–15 ms on lavapipe) | Fork | — | No fork (ticket) |

## Decision
Option A, with ADR 0390's changes. GPUI stays as it is. Upstream recommendations, in
order of value for software rendering (VMs, remote desktop):
1. **Present without blocking the main thread** (wgpu `PresentMode::Mailbox` or
   `Immediate` where the surface offers it, or hand present to a thread). On lavapipe the
   main thread waits 2–30 ms per frame for raster and present. Work that arrives in that
   window waits for it.
2. **Damage-limited redraws.** Every frame re-rasterizes the whole 1440×900 window on the
   CPU; a status-bar change costs the same as a full repaint.
3. **Report the real refresh rate under Xvfb**, or use a 60 Hz default when the mode's
   rate is implausible (below 30 Hz). This matters for CI and agents, not for users.

## Consequences
- The hand-off part of the refresh span is ~0.1 ms when no frame is in flight. Its p95 is
  ≤ 3 ms in the after rounds, from frames of other views.
- `IRIDIS_PERF_DIAG=1` (with `GPUI_MEASUREMENTS=1`) is kept as the method for looking at
  any UI-thread wait (ADR 0391).
- The tail that remains is the VM's answer time under load (ADRs 0394, 0395), not the
  renderer.
