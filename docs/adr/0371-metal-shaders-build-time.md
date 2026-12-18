# 0371 — macOS builds compile GPUI's Metal shaders at build time; `--runtime-shaders` is the opt-in fallback without Xcode

**Status:** accepted
**Date:** 2026-12-18 · **Decided by:** macOS prep lane (Claude) under spec §13.0 · **Tickets:** macOS test build (F-01 packaging later)

## Context
GPUI renders with Metal on macOS (`gpui_platform_apple` 0.3.0, the version ide-ui links
through gpui-kit 1.0.0 and `gpui_platform_macos`). Its shaders are `src/shaders.metal`, and
there are two ways to get them into the app:

- **Default (build time).** The build script generates `scene.h` with cbindgen. It then
  runs `xcrun -sdk macosx metal -gline-tables-only -mmacosx-version-min=12.0 -MO -c` and
  `xcrun metallib`. The `.metallib` is embedded with `include_bytes!` and loaded with
  `newLibraryWithData` when the renderer is created. Loading is a deserialization: no
  compiler runs on the user's Mac.
- **Feature `runtime_shaders`.** The build script stitches `scene.h` and the source into
  one `.metal` file, which is embedded as a string. When the renderer is created (opening
  the window, before the first frame), `newLibraryWithSource` compiles it synchronously, on
  every launch.

The `metal` compiler comes with **Xcode**, not with the Command Line Tools. From Xcode 26
on, it is a separate component (`xcodebuild -downloadComponent MetalToolchain`). Without
it, the default build fails inside gpui_platform_apple's build script with
"cannot execute tool 'metal'". That is the most likely first-build surprise on a Mac that
has only the CLT.

The founder tests on their own Apple Silicon Mac. Performance is priority 1, and
`launch.cold` / `ttw.*` count from process start, so anything on the path to the first
frame counts against them.

## Research
- Read in `gpui_platform_apple-0.3.0`: `build.rs` and `src/metal_renderer.rs`
  (`new_internal`: `newLibraryWithSource_options_error` with `runtime_shaders`,
  `newLibraryWithData_error` otherwise; both run on the thread that creates the window's
  renderer).
- No measurement was possible here: this machine is Linux. Compiling Metal source at run
  time means a full MSL front end and AIR generation for every pipeline function. The
  system's Metal compiler cache may shorten later launches, but Apple documents no
  guarantee for source libraries, and the first launch after an OS or driver update pays in
  full. Build-time compilation costs nothing at launch, whatever the cache state.
- `cargo xtask demo macos --smoke` records `ui.first_frame` and `editor.file_visible` from
  the built app, so the founder's Mac can measure both variants. The ADR's numbers come
  from there.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. Build-time `.metallib` (GPUI's default), with a probe that compiles a tiny kernel before the build and explains how to fix a missing compiler; `--runtime-shaders` as an explicit fallback** | Nothing compiled at launch | Needs full Xcode (about 3 GB more, plus the Metal component on Xcode 26). A clear message within a second, not a build-script panic after minutes | Same rendering | — |
| B. `runtime_shaders` always | Shader compile on the first-frame path at every launch (unmeasured; likely tens of ms or more on a cold cache) | CLT is enough | Same | Startup numbers from the Mac would include a cost release builds won't have |
| C. Pick automatically: runtime shaders when `metal` is missing | A, or silently B | No question asked | Same | A slow build nobody chose, and Mac numbers that are not comparable without anyone noticing |
| D. Commit a prebuilt `.metallib` (like the Windows `.cso` files, ADR 0280) | Same as A | No Xcode needed | Same | GPUI's build script has no `GPUI_SHADERS_DIR`-style input for Metal, so this means patching the crate. A Linux machine can't produce one licence-clean (needs Apple's compiler) |

## Decision
Option A. `cargo xtask demo macos`:
- checks `xcode-select -p` and the macOS SDK (`xcrun --show-sdk-path`), and names
  `xcode-select --install` if they are missing;
- compiles a one-line kernel with the same `xcrun -sdk macosx metal
  -mmacosx-version-min=12.0` as GPUI's build script. If that fails, it stops with the fix
  (install Xcode, `xcode-select --switch`, `xcodebuild -downloadComponent MetalToolchain`)
  and names the fallback;
- with `--runtime-shaders`, builds ide-ui with feature `macos-runtime-shaders`
  (→ `gpui_platform/runtime_shaders`), skips the probe, and records
  `IridisShaders = runtime` in `Info.plist`, so a trace or bug report shows which variant
  ran.

`cargo xtask check-macos` checks both variants (ADR 0373).

## Reasoning
1. **Performance.** Build-time shaders keep the compiler off the first-frame path. The
   fallback exists, but it is never chosen silently, so numbers from the Mac stay
   comparable.
2. **Developer experience.** The probe turns the likeliest failure into one message with
   the exact commands. The founder can still build in minutes with only the CLT when Xcode
   isn't wanted.
3. **UI polish.** Same shaders either way.

## Consequences
- The founder's README asks for Xcode, and gives the CLT-only path as the fallback.
- When the gpui pin moves, check that `build.rs` still uses `-mmacosx-version-min=12.0`.
  The probe and `LSMinimumSystemVersion` (ADR 0374) follow it.
- F-01 (signed release builds) inherits A.

## How to overrule
Make `--runtime-shaders` the default in `xtask/src/demo/macos.rs` (B), or enable
`macos-runtime-shaders` in ide-ui's default features.
