# 0333 — Where the GPU floor's ~43 ms go: GPUI init and window creation measured; Xvfb's reset wait removed from the harness; upstream recommendations for GPUI

**Status:** accepted (lead, at merge)  
**Date:** 2026-12-18 · **Decided by:** implementing agent for P-05, under spec §13.0 · **Tickets:** P-05

## Context
P-05 asked for a breakdown of GPUI init (~14 ms) and window creation (~35 ms) on the Intel
iGPU, cutting what is ours and recording what is GPUI's with a recommendation. The floor
(ADR 0332) is now pure platform: exec, GPUI init, one window, one frame of one line of text.

## Method
- **perf record** on the host's perf, run inside the run container (`--cap-add PERFMON`).
  The host caps sampling at 1 kHz and hides kernel symbols (`kptr_restrict`), so the profiles
  rank user-space costs but cannot split kernel time.
- **strace -f -tt -T** for the syscall timeline: font files, Vulkan loader manifests, X11
  round trips, i915 ioctls.
- **A probe build** for wall-clock time per step. It used a scratch copy of
  `gpui_platform_linux` and `gpui_renderer_wgpu` 0.3.0 with `Instant` timers around each
  step, via a temporary `[patch.crates-io]` that was not committed. 40 floor launches,
  interleaved with the reset A/B below.
- **Standalone checks:**
  - naga 31.0.1 on GPUI's WGSL;
  - x11rb's `XCBConnection::connect` against a fresh Xvfb, one with `-noreset` and one
    without.

## Findings (Intel UHD, Mesa 25.2.8 ANV, warm shader cache, Xvfb `-noreset`; p50 / p95 ms, n=40)

| Step (on the main thread, in order) | p50 | p95 | Whose |
|---|---:|---:|---|
| exec → `process.start`: kernel exec, ld.so loads ~20 libraries, relocations | 2.0 | 2.1 | platform |
| `CosmicTextSystem::new`: fontdb parses fontconfig's XML and scans the system fonts (8 files here) | 1.6 | 2.6 | GPUI (cosmic-text / fontdb) |
| `LinuxDispatcher::new`: one worker thread per core (16) | 0.5 | 1.6 | GPUI |
| X11 connect, extensions, XInput, xkb keymap | 0.8 | 2.1 | GPUI / X server |
| xkb compose table for the locale (parses the Compose file) | 1.7 | 3.0 | GPUI (xkbcommon) |
| rest of `Application::new` → `ui.app_init` | ~1.6 | | GPUI |
| `wgpu::Instance::new` (Vulkan loader: layer and ICD manifests, `libvulkan_intel` load; GL backend probe) | 3.6 | 5.6 | wgpu / loader |
| `enumerate_adapters` | 1.4 | 2.2 | wgpu / ANV |
| `request_device` → `vkCreateDevice` | 13.0 | 19.4 | ANV + i915 kernel driver |
| shader module: naga parses, validates and writes SPIR-V for GPUI's 1,555-line WGSL | 3.6 | 5.6 | GPUI / naga |
| second shader module (subpixel variant, same WGSL + 28 lines) | 3.5 | 6.0 | GPUI / naga |
| render pipelines (`vkCreateGraphicsPipelines` from Mesa's disk cache) | 6.8 | 10 | wgpu / ANV |
| surface, swapchain, atlas, rest of `WgpuRenderer::new` | ~4.2 | | wgpu / ANV |
| `ui.window_opened` → `ui.first_frame` (layout, one line of glyphs, submit) | 1.1 | 1.4 | GPUI |
| **floor (launch → first frame)** | **42.5** | **66.5** | |

About 80% of the floor is creating the GPU device and the renderer: `WgpuRenderer::new` is
33.6 ms p50. The single largest step is ANV's `vkCreateDevice`, at 13 ms. Second is naga
translating the same WGSL twice, 7 ms, about 70 million instructions. The profile agrees:
naga has 7–10% of all samples, and is the largest user-space item after libc.

### Ours, and what was cut
- **The harness's Xvfb reset (cut).** An X server regenerates itself when its last client
  disconnects. A client that connects within ~10 ms of that waits for the regeneration.
  perf-e2e starts runs back to back, so every run after the first paid **7–8 ms** in
  `XCBConnection::connect`. A desktop never pays this, because its server always has other
  clients. Measured A/B, same binary, interleaved, n=20 each:

  | Xvfb | `x11_connect` p50 | `ui.app_init` p50 | `ui.first_frame` p50 / p95 |
  |---|---:|---:|---:|
  | default (resets), launch right after another | 7.76 | 16.0 | 51.4 / 71.1 |
  | `-noreset`, launch right after another | 0.15 | 7.4 | 42.5 / 66.5 |

  The harness now starts its private Xvfb with `-noreset`. The fix applies to every GUI
  scenario and every renderer. GUI numbers from before this change carry the wait.
- **The highlight work (cut, ADR 0330).** It took ~100 ms of query compile on a startup
  thread and was the long pole on the GPU. The thread is gone.
- **The IDE's own startup work above the floor** (library fixture, Intel, probe build, p50):
  - `gpui_kit::init` (gpui-component's init): 1.6 ms;
  - `editor::elixir::init` (the language config's indent regexes): 0.5 ms;
  - theme, actions and languages: 0.1 ms;
  - session, recovery and prefetch start: 0.3 ms;
  - `Workspace::new`: 1.3 ms;
  - the workspace's first frame (layout, shaping and rasterising the visible text, the
    file tree and the status bar): ~6 ms.

  That is ~10 ms in all, which is `ttw.s1` − floor. The project walk, outline and file read
  run on the prefetch thread and finish before the window does. No single item is large
  enough to cut without touching gpui-component or the Phase C lane's views. The first frame
  is where the time is, and it scales with what the first screen shows.

### GPUI's, with recommendations (upstream; no fork)
1. **Translate the WGSL once, off the critical path (~6 ms).** The renderer creates two
   shader modules from the same 1,555 lines of WGSL. naga's WGSL front end is ~3 ms per
   module. Options, best first:
   - parse to naga IR on a background thread started in `Application::new` (the IR does not
     depend on the device) and pass `ShaderSource::Naga`;
   - create the subpixel module only when subpixel text is first drawn;
   - parse the shared base once and splice in the subpixel entry points.
2. **Create the device in parallel with platform init (up to ~6 ms).** Instance, adapter
   and device creation (~18 ms) wait for the first `open_window`. The X11 connection, xkb
   and text system (~6 ms) could run beside it. The surface-compatibility test can happen
   when the window exists, against the device already created.
3. **Vulkan before GL.** `Instance::new` asks for `VULKAN | GL`. On a desktop with libEGL,
   the GL backend's EGL init also runs on every launch. That could not be measured here (the
   run image has no libEGL). Initialising GL only when Vulkan yields no adapter avoids it.
4. **Lazy compose table (~1.7 ms).** The locale's Compose file is parsed at startup.
   It is only needed at the first dead key or Compose sequence.
5. **Font scan.** fontdb parses fontconfig's configuration and every system font's tables at
   startup: 1.6 ms for 8 fonts here. That grows with the font count, and desktops often have
   hundreds of fonts. A cached index, or loading only the families asked for, keeps it flat.
   This was not measured with a large font set.

Not ours or GPUI's: `vkCreateDevice` (13 ms: ANV and i915 context setup, mostly kernel time
that the profile cannot resolve), pipeline creation from Mesa's cache (~7 ms), and the
cold-cache case (~170 ms more, ADR 0331). The software-present copy thread, `WSI swapchain
q`, is 16–21% of samples. It is an Xvfb artifact (no DRI3) and runs after the frame is
submitted.

## Alternatives

| Option | Performance | Developer experience | UI polish |
|---|---|---|---|
| **A. Fix the harness artifact, record GPUI's costs, recommend upstream (chosen)** | Removes 7–8 ms of measurement error now; the ~12 ms of GPUI items stays until upstream changes | No fork to rebase across GPUI's pre-1.0 churn | n/a |
| B. Fork `gpui_renderer_wgpu` / `gpui_platform_linux` via `[patch]` and apply 1–4 ourselves | ~12–15 ms off the floor on this machine | A fork of two fast-moving crates, merged by hand on every GPUI bump | n/a |
| C. Hide the window until the workspace is ready | None: the floor is the platform cost either way | n/a | Worse: a blank or late window |
| D. Leave the harness as is | Every GUI number 7–8 ms high, and the floor's breakdown misattributed to X11 | n/a | n/a |

B is the fallback if upstream declines items 1 and 2. They are self-contained: about 50
lines in `wgpu_context.rs` and `wgpu_renderer.rs`. A fork costs more in rebases than ~12 ms
is worth while GPUI moves weekly.
