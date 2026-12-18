# 0374 — `cargo xtask demo macos`: build Iridis.app on the founder's Mac, ad-hoc signed, with the sample project beside it

**Status:** accepted
**Date:** 2026-12-18 · **Decided by:** macOS prep lane (Claude) under spec §13.0 · **Tickets:** macOS test build; F-01 (Developer ID signing, notarization, installers) stays open

## Context
The founder wants to test Iridis on their own Apple Silicon Mac. The Windows demo is
cross-built on Linux (ADR 0280), but the same isn't possible for macOS. Linking needs
Apple's SDK, and Apple's licence restricts that to Apple hardware. GPUI's Metal shaders
need Xcode's compiler (ADR 0371). Hosted macOS CI is off. So the build runs on the Mac
itself, and it should be one command with as few first-build surprises as possible.

## Research
- **Minimum macOS.** gpui_platform_apple compiles its Metal library with
  `-mmacosx-version-min=12.0`, and its macOS code checks at run time for newer releases
  (13.3, 14) for optional features. rustc's default deployment target for
  `aarch64-apple-darwin` is 11.0. Building with `MACOSX_DEPLOYMENT_TARGET=12.0` and
  declaring `LSMinimumSystemVersion` 12.0 keeps the binary, the metallib and the bundle
  in agreement.
- **Signing.** On Apple Silicon every executable must carry a signature. The linker
  ad-hoc signs, but adding `Info.plist` and resources around the binary needs the bundle
  signed as a whole for `codesign --verify` and Gatekeeper's assessment. An app built on
  the same Mac has no quarantine attribute, so an ad-hoc signature is enough to open it by
  double-click. A copy downloaded with a browser on another Mac gets quarantined. Since
  macOS 15 it then needs System Settings → Privacy & Security → Open Anyway (or
  `xattr -dr com.apple.quarantine`). Developer ID and notarization are F-01.
- **Zip.** The xtask's own ZIP writer (ADR 0280) records MS-DOS attributes, so the
  executable bit would be lost on extraction. `ditto -c -k --sequesterRsrc --keepParent`
  is Apple's tool for this and keeps modes and the signature intact.
- **Where the sample project goes.** Inside the bundle is wrong: Mix and Expert would write
  `_build/` into the signed app. Beside the app matches the Windows layout. ide-ui looked
  only next to the executable (`Contents/MacOS/`), so it now also looks next to `X.app`
  when the executable is at `X.app/Contents/MacOS/`.
- **Icon.** The repository has none (no `.icns` or artwork), so the bundle uses the
  generic app icon.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| A. Cross-build on Linux like Windows | — | — | — | **Not possible licence-clean** (SDK, metal) |
| B. `cargo-bundle` / `cargo-packager` | Same binary | Another tool to install on the Mac; its own config format | Same | Third-party packaging logic between us and the plist |
| **C. `cargo xtask demo macos` on the Mac: prerequisite checks, `cargo build --release --locked` per target, `lipo` for universal, binary checks, bundle written from pure functions (plist, layout) tested on Linux, `codesign --sign -`, `ditto` zip, optional `--smoke` start** | Release profile (thin LTO), build-time shaders by default | One command; every failure names its fix; refuses a dirty tree like `demo windows` | Same | Mac-only steps are verified only on the Mac |

## Decision
Option C.
- **Command:** `cargo xtask demo macos [--arch arm64|x86_64|universal] [--runtime-shaders]
  [--smoke] [--out <dir>] [--allow-dirty]`. `--arch` defaults to the Mac's own
  architecture, which is arm64 on the founder's Mac. x86_64 and universal are there for
  Intel testers and cost nothing extra to keep.
- **Before building:** a refusal on a dirty tree; `xcode-select -p`; the macOS SDK; the
  Rust targets installed; the Metal probe (ADR 0371).
- **Build:** `MACOSX_DEPLOYMENT_TARGET=12.0 cargo build --release --locked -p ide-ui
  --target <triple>` into the normal target directory.
- **Checks on the binary:** `lipo -archs` matches the request; `otool -l` minos is 12.0;
  `otool -L` lists only `/usr/lib` and `/System/Library` (a warning otherwise, for example
  if a Homebrew library got linked).
- **Bundle:** `Iridis.app/Contents/{Info.plist, MacOS/iridis,
  Resources/THIRD-PARTY-NOTICES.txt}`. `Info.plist` has `CFBundleIdentifier`
  `dev.iridis.Iridis` (the `app_id` the app already gives GPUI), the workspace version as
  `CFBundleShortVersionString`/`CFBundleVersion`, `LSMinimumSystemVersion` 12.0,
  `NSHighResolutionCapable`, `NSSupportsAutomaticGraphicsSwitching` (GPUI prefers the
  low-power GPU), the developer-tools category, and the custom keys `IridisCommit` and
  `IridisShaders`. Keys are sorted. `plutil -lint` checks it.
- **Package folder** `Iridis-demo-macos-<arch>/`: the app, `README.md`
  (docs/demo/README-macos.md), `THIRD-PARTY-NOTICES.txt` (`notices::generate` for the
  target, now with a Metal shader note), and `sample_project/` (the tracked files of
  `fixtures/library`, byte-exact).
- **Then:** `codesign --force --sign - --timestamp=none` on the app,
  `codesign --verify --strict`, and the `ditto` zip. With `--smoke`, after zipping, the app
  starts once on the sample project with a fresh `IRIDIS_DATA_DIR` and
  `IRIDIS_TRACE_EXIT_AFTER=editor.file_visible`. The command reports `ui.first_frame` and
  `editor.file_visible`, or fails after 60 s. A `.build.txt` records the commit and every
  check.

## Reasoning
1. **Performance.** A release build with build-time shaders: the same thing F-01 will
   ship, so the founder's numbers mean something. `--smoke` gives the first macOS
   `ui.first_frame` with no extra tooling.
2. **Developer experience.** One command, local, free. The likely failures (no CLT, no
   Metal compiler, no Rust target, dirty tree) stop in seconds with the exact fix.
3. **UI polish.** A real bundle: Dock name, menu bar title, Retina flag.

## Consequences
- What only the Mac can verify is listed in docs/demo/build-macos-locally.md
  ("First-build troubleshooting").
- F-01 replaces ad-hoc signing with Developer ID plus hardened runtime and notarization.
  The bundle layout and plist stay.
- If artwork appears, add `CFBundleIconFile` and `Contents/Resources/Iridis.icns` in
  `layout`.

## How to overrule
Use `cargo-bundle` (B) with the same plist keys, or move `sample_project` elsewhere by
changing `layout` and `paths::sample_candidates` together.
