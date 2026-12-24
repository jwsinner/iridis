# 0280 — Build the Windows demo on Linux: cross-build with shader bytecode taken from a known-good exe

**Status:** accepted. Amended 2026-12-24 by ADR 1233 (WX-01): the 16 `.cso` files are now committed (option G) under `xtask/assets/d3d11-shaders/`, and the image is built from `xtask/docker/windows-cross.Dockerfile`. ADR 1234 adds the native build on Windows.  
**Date:** 2026-12-18 · **Decided by:** lead agent (Claude) under spec §13.0; implemented by the demo cross-build lane · **Tickets:** demo (ADR 0007 follow-up)

## Context
ADR 0007 built the Windows demo on a hosted `windows-2025` runner (`.github/workflows/demo.yml`)
and published it as the `demo-latest` prerelease. The founder has turned GitHub Actions off
because of cost, and doesn't want it used. The last published zip was built from 5cd3cca.
Development happens on Linux, with no Windows machine, no Wine and no sudo.

Rust cross-compiles to `x86_64-pc-windows-msvc` with `cargo xwin`: the GUI compiled and linked
that way in the A-04 research (`docs/research/frontend-gpui-windows.md` §1.4). The only blocker is
GPUI's D3D11 renderer. `gpui_renderer_d3d11` 0.3.0's `build.rs` compiles `src/shaders.hlsl` into 16
`.cso` files (8 modules × `vs_4_1`/`ps_4_1`, `/O3` in release) with `fxc.exe`, and `fxc.exe` only
runs on Windows. Without it, debug builds get 0-byte placeholder shaders (the exe can't create a
renderer), and release builds panic. The build script also takes `GPUI_SHADERS_DIR`, a directory
of precompiled `.cso` files with the names `shader_object_name()` gives (`<module>_<vs|ps>.cso`).

## Research
- **Which renderer.** `cargo tree --target x86_64-pc-windows-msvc -p ide-ui -i …`:
  ide-ui → gpui-kit 1.0.0 → gpui_platform 0.3.0 → gpui_platform_windows 0.3.0 →
  **gpui_renderer_d3d11 0.3.0**. `gpui-fast-d3d11` 0.1.23 is in `Cargo.lock` but not in ide-ui's
  Windows tree, and its `shaders.hlsl` is different.
- **Same source as the published exe.** In 5cd3cca's `Cargo.lock` and in today's,
  gpui_renderer_d3d11, gpui_platform_windows, gpui_platform and gpui-kit have the same versions
  and crates.io checksums. A crate's checksum covers its whole `.crate`, so `shaders.hlsl` and
  `build.rs` are the same bytes (SHA-256 of `shaders.hlsl`: `2ad091dc…95b8e2`).
- **The bytecode is in the exe.** The renderer embeds each `.cso` with `include_bytes!`. The
  published `iridis.exe` (36,784,640 bytes, SHA-256 `d39aa03a…a344b`) holds **15** DXBC
  containers, not 16. `subpixel_sprite_vertex` is `return monochrome_sprite_vertex(...)`, so fxc
  gives the same bytes for both, and the linker kept one copy.
- **The mapping is unambiguous.** Each container has a program-type token (`SHDR`/`SHEX`:
  7 vertex, 8 pixel, all model 4.1), bound resources (`RDEF`) and signatures (`ISGN`/`OSGN`).
  Read against `shaders.hlsl`, every module has its own fingerprint: the `StructuredBuffer` it
  reads (`quads`, `shadows`, `underlines`, `path_tiles`…, `mono_sprites`, `poly_sprites`), the
  `*FragmentInput` it passes between the stages, and its render-target count (subpixel writes
  two). `quad` and `opaque_quad` both read `quads`, but `opaque_quad` passes only `SV_Position`
  and `COLOR0`. Cross-checks: each module's vertex output signature equals its pixel input
  signature (registers and masks too), and the 15 containers appear in the exe in
  `shader_bytes()`'s order (with the shared vertex shader once). None has a debug (`SDBG`) chunk,
  and all were made by "Microsoft (R) HLSL Shader Compiler 10.1". The table and its checks are in
  `xtask/src/demo/dxbc.rs`. The resulting hashes are in `docs/demo/build-windows-locally.md`.
- **Cross-build.** cargo-xwin 0.25 in the `iridis-xwin:spike` image (Ubuntu 24.04, clang 18,
  lld-link, llvm-lib, llvm-rc). On the host, `cargo xwin` hits a clang-cl symlink clash, so it
  runs in Docker with `~/.cargo`, `~/.rustup` and `~/.cache/cargo-xwin` mounted. gpui's own
  build script embeds `gpui.manifest.xml` (PerMonitorV2, Common Controls 6) through
  embed-resource and llvm-rc, and fails the build if it can't.
- **Other HLSL compilers on Linux.** `dxc` targets shader model 6 (DXIL) only, but D3D11 needs
  DXBC (models 4/5). Ubuntu 24.04's `vkd3d-compiler` (1.2, in the image) has no HLSL frontend.
  Newer vkd3d-shader versions have one, but their output isn't fxc's and is untested with GPUI.
  `fxc.exe` isn't in the xwin splat (headers and import libraries only), so Wine would need the
  full Windows SDK installer as well as Wine itself, and neither is available here.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| A. Hosted CI (`demo.yml` on `windows-2025`) | Native fxc `/O3` | Push and wait; no local step | Same | **Rejected: billing.** The founder turned Actions off |
| B. The founder builds on Windows | Native | Needs Rust, VS Build Tools and the SDK on his machine, and his time for each build | Same | Blocks every demo on the founder |
| C. Wine + fxc from the Windows SDK | Native fxc bytes | Wine and the SDK installer to fetch and keep working; no sudo here | Same | fxc isn't in the xwin splat; Wine isn't installed |
| D. dxc | — | — | — | **Not possible:** DXIL only, and D3D11 needs DXBC |
| E. vkd3d-shader HLSL compiler | Unknown codegen quality | Build a newer vkd3d from source | Risk of rendering differences | Output not fxc's; untested on D3D11 drivers |
| **F. Extract fxc's bytecode from the known-good published exe; cross-build with `GPUI_SHADERS_DIR`** | **Same bytes as fxc `/O3`**, so the GPU runs the same code as the CI build | One command (`cargo xtask demo windows`), local, free | Same rendering as CI | Needs a Windows-built exe for this `shaders.hlsl`; lld-link instead of link.exe |
| G. F, with the 16 `.cso` files committed | Same as F | Works from a clean checkout without the exe | Same | Opaque binaries in git that review can't regenerate; the exe is already the record |

## Decision
Option F. `cargo xtask demo shaders --from <exe>` extracts and verifies the 16 files.
`cargo xtask demo windows` re-verifies them, cross-builds `iridis.exe` in Docker
(`cargo xwin build --release --locked --target x86_64-pc-windows-msvc -p ide-ui` with
`GPUI_SHADERS_DIR`), checks the exe, and writes `Iridis-demo-windows-x86_64.zip` with the layout
`demo.yml` used. The zip holds `iridis.exe`, `README.md` (`docs/demo/README-windows.md` with CRLF
line endings, as the Windows checkout gave it) and `sample_project/` (the tracked files of
`fixtures/library`, byte-exact). The `.cso` files are **not** committed.

## Reasoning
1. **Performance.** F ships the exact bytecode fxc produced with `/O3` on Windows, not another
   compiler's. GPU work is identical to the CI build. C would give the same result at much
   higher cost; E risks slower or wrong shaders.
2. **Developer experience.** F is local, free and repeatable for any commit. It needs no
   Windows and no founder time, and it reuses the Docker image and xwin cache that already
   exist. The shaders change only when the gpui pin changes, and `shaders.hlsl`'s pinned SHA-256
   catches that.
3. **UI polish.** Same shaders and the same embedded manifest as the CI build, so the rendering
   and DPI behaviour don't change.

G is close, but committing binaries we can't regenerate in the repo trades reviewability for a
small convenience. Any Windows-built exe with these shaders is a valid source, including
the cross-built one: its embedded shaders are byte-identical, and the check proves it. So the
source can't be lost as long as one demo zip is kept. If it ever is lost, a single
`fxc` run on Windows regenerates the files (§1.4 of the research has the script).

**Redistribution.** The `.cso` files are compiled from GPUI's `shaders.hlsl` (Apache-2.0). Every
demo zip already redistributes them inside `iridis.exe`. The Windows SDK's terms don't claim
fxc's output, so committing them would not be a licence problem either. The reason not to
commit them is reviewability, not licensing. Not legal advice. Apache-2.0 §4 does require a
copy of the licence with object-form redistribution, and the demo zip carries no third-party
notices (true of the CI zip too). A licence/notices file must be in place before any
public build. cargo-xwin downloads the MSVC CRT and Windows SDK libraries under Microsoft's
licence (`XWIN_ACCEPT_LICENSE=1`). That is the same CRT a Windows build links, under the same
Visual Studio Build Tools terms.

## Consequences
- `demo.yml` is no longer the build path. It stays as the record of the layout, and Actions
  stays off. Publishing is a manual `gh release` by the lead.
- What only Windows can verify: that the exe starts, creates a D3D11 device and renders, and
  that lld-link's output behaves like link.exe's. The local checks cover the PE header,
  imports, embedded shaders and manifest. The founder's first run is the smoke test.
- When the gpui pin moves, `demo shaders` and `demo windows` refuse to run (renderer version
  or `shaders.hlsl` hash). New `.cso` files then need one fxc run on Windows, and the table in
  `dxbc.rs` needs updating for the new `shaders.hlsl`.
- Follow-up: third-party licence notices in the demo package before any public build.

## How to overrule
If the founder prefers building on Windows (B), or turning CI back on (A), nothing in the
product changes. `cargo xtask demo` becomes optional, and `demo.yml` works as before. If he
wants the shaders committed (G), copy the `demo shaders` output to
`vendor/gpui-shaders/0.3.0/` and point `GPUI_SHADERS_DIR` there.
