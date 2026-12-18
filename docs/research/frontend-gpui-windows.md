# Research: frontend choice and Windows build path (GPUI + gpui-component vs Tauri + CodeMirror)

**Status:** decision-record draft (input to A-04 / A-06; does not replace the A-04 spike measurements)
**Date:** 2026-12-18 · **Author:** research agent · **Priorities applied:** 1 performance, 2 devx, 3 UI polish
**Scratch project:** `/tmp/claude-1000/s/780932467881/scratchpad/research/gpui-hello` (Docker images `iridis-linux-build:spike`, `iridis-xwin:spike`, `iridis-linux-run:spike`)

Everything below was checked against the published crate sources in `~/.cargo/registry/src/index.crates.io-1949cf8c6b5b557f/` (abbreviated `$REG`) or a cited URL, unless it is explicitly marked *unverified*.

---

## 0. Summary

- **Recommendation:** GPUI + gpui-component for the demo and as the A-04 primary path (consistent with T1). The editor with tree-sitter Elixir highlighting and line numbers compiled and **rendered correctly on Linux** (screenshot: `docs/research/img/gpui-hello-linux-xvfb.png`), and **HEEx `~H` injection works** once `tree-sitter-heex` is registered (3 lines of code).
- **Use `gpui-kit 1.0.0` rather than `gpui-component` directly.** `gpui 0.3.0` on crates.io no longer has platform backends in it; they live in `gpui_platform` / `gpui_platform_{windows,linux,macos}`. `gpui-kit` pins the matching set and exposes `gpui_kit::application()`.
- **Blocker for the existing repo:** GPUI 0.3.0 needs **Rust ≥ 1.100** (`str::trim_prefix`, used in `gpui-macros 0.3.0`). The repo pins 1.98.1 in `rust-toolchain.toml`, in `Cargo.toml` `rust-version`, and in `.github/workflows/demo.yml`. All three must move to **1.100.1**.
- **Windows build tonight:** build natively on the hosted `windows-2025` runner (the job already exists in `demo.yml`). A cross-compile from Linux with `cargo-xwin` **compiles and links** in debug and release. It **cannot produce a working renderer without precompiled D3D11 shaders**, though, because `fxc.exe` only runs on Windows and GPUI has no runtime-shader path on Windows. The fix (§1.4) is to compile the 16 `.cso` files once on a Windows runner, vendor them, and set `GPUI_SHADERS_DIR`. After that, Linux can cross-build Windows binaries.
- **Licenses:** no GPL/LGPL/AGPL-only crate in the graph on any target. Four permissive licenses are outside the current `deny.toml` allowlist and need a recorded decision: `0BSD`, `CC0-1.0`, `BSL-1.0`, plus `CC0-1.0` for `tiny-keccak` on Linux (§4).

---

## 1. GPUI 0.3.0 on Windows

### 1.1 Where the Windows backend lives
- `gpui-0.3.0` (Apache-2.0, repo `zed-industries/gpui`) is now platform-agnostic. `$REG/gpui-0.3.0/src/platform/` contains only traits, a test platform and keyboard helpers, and its examples call `gpui_platform::application()` (`$REG/gpui-0.3.0/examples/hello_world.rs:11`).
- `gpui_platform 0.3.0` picks the backend per target (`$REG/gpui_platform-0.3.0/Cargo.toml` lines 122–157, `src/*.rs` `current_platform()`):
  - Windows: `gpui_platform_windows 0.3.0` → `gpui_renderer_d3d11 0.3.0` (feature `d3d11`, on by default). **D3D11 is the only Windows renderer**; without `d3d11` the crate compiles an `unavailable` renderer (`$REG/gpui_platform_windows-0.3.0/src/graphics.rs:1-9`).
  - Linux: `gpui_platform_linux 0.3.0` + `gpui_renderer_wgpu 0.3.0` (wgpu 31, Vulkan/GL). Blade is gone.
  - macOS: `gpui_platform_macos` (Metal; has a `runtime_shaders` feature, macOS/iOS only).
- Windows deps include `accesskit_windows 0.34` (screen reader groundwork for A-04 item 8) and `windows 0.62`.

### 1.2 Build-time requirements on Windows
- `$REG/gpui_renderer_d3d11-0.3.0/build.rs` compiles `src/shaders.hlsl` (1,420 lines) into 16 `.cso` files: 8 modules (`quad, opaque_quad, shadow, path_tile, underline, monochrome_sprite, subpixel_sprite, polychrome_sprite`) × vertex/pixel, profile `vs_4_1`/`ps_4_1`, flags `/O3` in release and `/Od /Zi` in debug. It does this with **`fxc.exe` from the Windows SDK**, found by `find_msvc_tools::find_windows_sdk` or `GPUI_FXC_PATH`.
- The shaders are embedded with `include_bytes!` (`src/directx_renderer.rs:1793`). There is **no runtime HLSL compilation** (no `D3DCompile`), and **no `runtime_shaders` feature on Windows** (that feature in `gpui_platform` only forwards to macOS/iOS).
- `gpui` build.rs embeds a Windows manifest through `embed-resource 3.0.12` (feature `windows-manifest`). On a non-Windows host targeting `*-windows-msvc`, that needs `llvm-rc` (`$REG/embed-resource-3.0.12/src/non_windows.rs:52-53`).

### 1.3 Cross-compiling from Linux: tested
| Attempt | Result |
|---|---|
| `x86_64-pc-windows-gnu` | Not possible here: no mingw (`embed-resource` wants `x86_64-w64-mingw32-windres`). Not pursued. |
| `cargo xwin build --target x86_64-pc-windows-msvc` (debug), cargo-xwin 0.25.0 in Docker `ubuntu:24.04` + `clang-18 lld-18 llvm-18` (host lacks `llvm-rc`/`llvm-lib`) | **Compiles and links** in 60 s. Output is a `PE32+ executable (console) x86-64`, 57 MB. **However**, build.rs writes **0-byte placeholder shaders** on non-Windows debug builds ("The resulting binary cannot create a D3D11 renderer", `build.rs:85-87`). The exe will not render. |
| same, `--release` | **Fails by design:** `panicked at gpui_renderer_d3d11-0.3.0/build.rs:55:13: Release builds for Windows compile shaders with fxc.exe, which only runs on Windows. Set GPUI_SHADERS_DIR to a directory containing the .cso files…` |
| same, `--release` with `GPUI_SHADERS_DIR` → placeholder dir (timing only) | Compiles and links: **1 m 42 s wall, 16 m CPU** on 16 cores (clean). Exe is 29.7 MB. Not runnable (empty shaders). |
| HLSL→DXBC on Linux without fxc | Ubuntu 24.04's `vkd3d-compiler` is 1.2 and has no HLSL frontend. No wine. Not viable tonight. |

The cargo-xwin MSVC CRT/SDK download is 1.2 GB in `~/.cache/cargo-xwin` and needs `XWIN_ACCEPT_LICENSE=1` (Microsoft's license).

### 1.4 Recommended Windows build path
1. **Tonight: native build on the hosted Windows runner** (the existing `demo.yml` on `windows-2025`). The runner image has the Windows SDK, so `fxc.exe` is found automatically.
   - Private-repo standard Windows runners have **2 vCPU / 8 GB / 14 GB SSD** ([GitHub docs](https://docs.github.com/en/actions/reference/runners/github-hosted-runners)).
   - From the measured 16 CPU-minutes for the hello app, a **cold release build is estimated at 15–25 min** on 2 vCPU. The workspace's `lto = "thin"` and Windows I/O/Defender overhead push this toward the upper end, and the real app adds more crates. With a warm `Swatinem/rust-cache`, estimate **3–6 min**.
   - Windows minutes are billed at a higher rate than Linux (historically 2×), so do not run it on every push.
   - Required change: `toolchain: "1.98.1"` → `"1.100.1"`.
2. **Next (devx): vendor the shaders, then cross-build from Linux.** A one-off Windows job (seconds, not minutes) runs `fxc` 16 times on the exact `shaders.hlsl` from `gpui_renderer_d3d11-0.3.0` and uploads the `.cso` files.
   - Commit them under e.g. `vendor/gpui-shaders/0.3.0/`.
   - Add to `.cargo/config.toml`: `[env] GPUI_SHADERS_DIR = { value = "vendor/gpui-shaders/0.3.0", relative = true }`. build.rs reads it only for Windows targets.
   - Then `cargo xwin build --release --target x86_64-pc-windows-msvc` from Linux (Docker image above) produces a runnable exe. That is *unverified at runtime*: we have no Windows machine, so smoke-test it on the runner once.
   - The shaders must be regenerated on every GPUI bump. Add a CI check that hashes `shaders.hlsl` against the vendored set.

   ```powershell
   # one-off shader job (windows-2025), after `cargo fetch`
   $hlsl = (Get-ChildItem "$env:USERPROFILE\.cargo\registry\src\*\gpui_renderer_d3d11-0.3.0\src\shaders.hlsl").FullName
   $fxc  = (Get-ChildItem "${env:ProgramFiles(x86)}\Windows Kits\10\bin\*\x64\fxc.exe" | Sort-Object FullName -Descending | Select-Object -First 1).FullName
   New-Item -ItemType Directory -Force out | Out-Null
   foreach ($m in 'quad','opaque_quad','shadow','path_tile','underline','monochrome_sprite','subpixel_sprite','polychrome_sprite') {
     foreach ($s in @(@('vertex','vs'), @('fragment','ps'))) {
       & $fxc /nologo /T "$($s[1])_4_1" /E "$($m)_$($s[0])" /Fo "out\$($m)_$($s[1]).cso" /O3 $hlsl
       if ($LASTEXITCODE) { exit 1 }
     }
   }
   ```

---

## 2. GPUI on Linux (this machine)

- `DISPLAY` and `WAYLAND_DISPLAY` are both **unset**, so nothing can run on the host display.
- Native `-sys` crates in the Linux graph: `yeslogic-fontconfig-sys 6.0.2` (pkg-config `fontconfig`, hard requirement), `freetype-sys 0.20.1`, `xkbcommon 0.8.0` (links `libxkbcommon`, plus `-x11`), `wayland-sys 0.31`, `x11rb 0.13` (pure Rust), and `wgpu-hal 31` / `ash` (Vulkan loaded at runtime).
- Host `pkg-config` check: `fontconfig`, `freetype2`, `xkbcommon`, `xkbcommon-x11`, `wayland-client`, `wayland-cursor`, `wayland-egl`, `x11`, `xcb`, `x11-xcb`, `vulkan` and `egl` are all **MISSING** (dev packages). Runtime libs are present: `libfontconfig1`, `libfreetype6`, `libxkbcommon0`, `libwayland-client0`, `libxcb1`, `libx11-xcb1`, `libvulkan1`, `mesa-vulkan-drivers`. `libxkbcommon-x11-0` is not installed.
- **Missing apt packages** (not installed, per instructions): `libfontconfig-dev libfreetype-dev libxkbcommon-dev libxkbcommon-x11-dev libwayland-dev libx11-xcb-dev libxcb1-dev libvulkan-dev` (runtime: `libxkbcommon-x11-0`).
- Host build (1.100.1) fails at `yeslogic-fontconfig-sys`: `The system library 'fontconfig' required by crate 'yeslogic-fontconfig-sys' was not found.`
- **Workaround used:** build in Docker (`iridis-linux-build:spike` = ubuntu:24.04 + the dev packages above, mounting the host's `~/.cargo` and `~/.rustup`). The clean debug build took **61 s** and succeeded.
- **Runtime check:** ran under Xvfb + lavapipe (software Vulkan) in `iridis-linux-run:spike`. The window rendered the editor with Elixir highlighting, line numbers, indent guides and HEEx injection. RSS was 217 MB, but that is a debug build on a software renderer and **not** a valid `mem.idle` number; A-04 must measure it on real GPUs.

---

## 3. gpui-component 1.0.0 (via gpui-kit 1.0.0)

**Packaging and pins.**
- `gpui-component 1.0.0` depends on `gpui = "=0.3.0"` (feature `gpui-pre`, default) and `gpui-base 1.0.0`, with an optional alternative backend `gpui-fast 0.1.23` (Longbridge's fork; not compiled in our build: `cargo tree -i gpui-fast` prints nothing).
- `gpui-kit 1.0.0` pins `gpui =0.3.0` and `gpui_platform =0.3.0`. **Works with gpui 0.3.0 from crates.io; no Zed git rev needed.**
- `gpui-kit` defaults enable `x11` but not `wayland`. Add `gpui_platform` with `features = ["x11","wayland"]` to get Wayland.

**Code editor.** It exists as `gpui_component::input::{EditorState, Editor}`. `EditorState = InputBaseState<EditorMode>` lives in `$REG/gpui-base-1.0.0/src/input/editor/mod.rs:105`.
- Defaults (`base/state.rs` ≈16196): line numbers on, tab size 2 with soft tabs, indent guides, folding, search.
- Other features:
  - soft wrap
  - multi-cursor: `AddCursorAbove/Below`, `state.rs:110,256-266`
  - undo/redo
  - diagnostics: `editor/diagnostics.rs`, `lsp_types`-shaped
  - decorations, inlay hints, semantic tokens, code actions
- Text storage is `ropey =2.0.0-beta.1`.

**Syntax highlighting.**
- Tree-sitter 0.27.3, enabled per language by feature.
- **Elixir is built in** (feature `tree-sitter-elixir` → `tree-sitter-elixir 0.3.5`, `highlighter/languages.rs:611-616`, extension `ex`).
- **HEEx is not built in.** Register it at runtime with `LanguageRegistry::singleton().register("heex", &GrammarConfig::new(...))` (`highlighter/registry.rs:579`). Injection languages are resolved by name through the registry (`highlighter.rs:1206`), so tree-sitter-elixir's `injections.scm` (`~H` → `heex`) works once `heex` is registered. **Verified visually.** `register_parser_factory` also allows dynamically loaded grammars.

**Large files.** The claims conflict:
- README: "Stable performance at 200K lines".
- API doc on `EditorState::new`: "handles large text up to about 50K lines".

*Unverified*; A-04 item 3 must measure 50k and 200k lines.

**LSP hooks.** Trait-based providers in `gpui-base/src/input/editor/lsp/`: `CompletionProvider` (incl. inline completion and resolve), `HoverProvider`, `DefinitionProvider`, `CodeActionProvider`, `InlayHintProvider`, `DocumentColorProvider`, `DocumentRangeSemanticTokensProvider`, plus `apply_lsp_edits`. No transport: `ide-lsp` (A-09) supplies the client.

**Other components** present in `src/`:
- `tree.rs`: virtualized, built on `uniform_list` (`gpui-base/src/tree.rs:510`)
- `virtual_list.rs`
- `list/`
- `dock/`: dock, tab panels, serializable
- `tab/`
- `resizable.rs`
- `command/`: "A command palette: a search field over a filtered list of commands…"
- `searchable_list`
- `select`
- `table`: virtual
- `theme/`: JSON themes, registry
- `title_bar`
- `status_bar`
- `notification`
- `sidebar`
- `dialog`

Icons: Lucide (ISC) via `gpui-kit-assets`. **No terminal component.**

**Known gaps for an Elixir IDE.**
1. HEEx needs manual registration. Elixir inside HEEx `<%= %>` and `{}` rendered in a single colour in our test. tree-sitter-heex's own injections (expression → elixir) may need the `elixir` name mapping checked.
2. Large-file limit unclear (50K vs 200K) → measure.
3. The editor owns its own rope. With `ide-doc` as the canonical store (§4 T9), we either keep two ropes in sync in-process (cheap: no IPC, deltas from `InputEditsEvent`) or adapt. Decide in B-01/B-02.
4. No LSP client or Expert wiring: providers only.
5. No terminal (see §6).
6. Not a full code editor by its own description ("aims at simple code editing"). Check minimap, multi-buffer, column selection and go-to-line in A-04.
7. IME, dead keys and screen readers are unmeasured; AccessKit is present.

---

## 4. Licenses (scratch project, `cargo metadata --filter-platform`)

| Target | Crates | Outside the `deny.toml` allowlist | GPL/LGPL/AGPL-only |
|---|---|---|---|
| x86_64-pc-windows-msvc | 468 | `enum-iterator`/`-derive` (0BSD), `notify 9.0.0` (CC0-1.0), `xxhash-rust 0.8.21` (BSL-1.0) | **none** |
| x86_64-unknown-linux-gnu | 590 | same, plus `tiny-keccak 2.0.2` (CC0-1.0) | **none** |
| aarch64-apple-darwin | 478 | same as Windows | **none** |

- The only GPL mention is `self_cell 1.3.0` = `Apache-2.0 OR GPL-2.0-only`, which is fine (choose Apache).
- All `gpui*` crates are Apache-2.0. No Zed GPL crates (`editor`, `terminal`, `workspace`) are in the graph.
- Bundled assets: Lucide icons (ISC). Only test fonts in gpui.
- **Action:** add `0BSD`, `CC0-1.0` and `BSL-1.0` to `deny.toml` (all permissive and compatible with any later licensing), or grant per-crate exceptions. This needs a recorded decision per §2. The script used is `/tmp/claude-1000/s/780932467881/scratchpad/scripts/lic.py`.

---

## 5. Tauri 2 + CodeMirror 6, for comparison (not built)

- **Cross-compile from Linux** is documented but marked "possible with caveats when using NSIS… not tested as much". It needs NSIS, LLVM/LLD, the `x86_64-pc-windows-msvc` target and `cargo-xwin`. **`.msi` only on Windows** (WiX). Cross-built installers need external signing ([Tauri: Windows installer](https://v2.tauri.app/distribute/windows-installer/)).
- Unlike GPUI, there are no shader blockers: a Tauri cross-build would very likely run. That is Tauri's one concrete advantage for *tonight*.
- **WebView2 runtime** ships with Windows 10 (April 2018+) and Windows 11. Install modes: `downloadBootstrapper` (default, +0 MB, needs internet), `embedBootstrapper` (+1.8 MB), `offlineInstaller` (+127 MB), `fixedRuntime` (+180 MB), `skip`.
- **Idle memory and launch: credible numbers are scarce.**
  - Better Stack: Tauri **311 ms** median launch (10 runs, command → first window) and **109 MB** idle (main ≈ 36 MB + webview processes), apparently on macOS ([Better Stack](https://betterstack.com/community/guides/scaling-nodejs/tauri-vs-electron-vs-deno-vs-electrobun/)).
  - On Windows/WebView2, [tauri#5889](https://github.com/tauri-apps/tauri/issues/5889) measured Tauri **at or above Electron** with shared memory counted: 399 MB vs 318 MB (postman.com) and 370 MB vs 312 MB (vscode.dev). Those are heavy pages; maintainers called the benchmarks "by no means a scientific report".
  - Conclusion: on Windows a webview frontend's footprint is Chromium-class. It fits the `mem.idle ≤ 300 MiB` webview budget only for a lean UI.

---

## 6. Terminal (IEx pane)

- `alacritty_terminal 0.26.0` is **Apache-2.0** and provides a VT parser, grid and PTY (`tty`). It is UI-agnostic and usable with GPUI: render the grid cells as GPUI text runs. `ide-proc` (A-07) can own the PTY and feed bytes into `alacritty_terminal::Term`.
- Existing permissive GPUI terminals:
  - `gpui-terminal 0.1.0` (MIT OR Apache-2.0, github.com/zortax/gpui-terminal)
  - `sigmadock-terminal 0.1.2` (MIT OR Apache-2.0)

  Both target **gpui 0.2.2** and `alacritty_terminal 0.25.1`, so they are **not drop-in for 0.3.0**.
- **Caution:** before reading or porting either, check its history for code derived from Zed's GPL `terminal`/`terminal_view` crates. Permissive license labels on small crates are not proof. Writing our own renderer on `alacritty_terminal` is a bounded task: a cell grid, cursor, selection, colours and resize.
- gpui-component has **no** terminal.

---

## 7. Comparison (1 = poor, 5 = best), against Iridis priorities

| Criterion (weight) | GPUI 0.3 + gpui-kit 1.0 | Tauri 2 + CodeMirror 6 |
|---|---|---|
| **Performance (×3)** | **5.** Native GPU renderer, one process, editor and core share memory (no delta IPC, no webview processes). Release exe 29.7 MB. Real `mem.idle`/`launch.cold` still unmeasured. | **3.** WebView2 is Chromium-class memory on Windows (§5) and WebKitGTK is the weakest on Linux. IPC for document deltas (spec §8.2). Launch ~0.3 s reported. |
| **Devx (×2)** | **4.** All Rust, one language, compiler-checked UI. Elixir + HEEx highlighting in ~30 lines. Fast incremental builds (1.6 s relink). Costs: Rust ≥ 1.100, pre-1.0 GPUI API churn, Windows shaders need a Windows runner once per GPUI bump, Linux needs dev packages (or Docker). | **3.** Mature web tooling and CodeMirror ecosystem (lezer-elixir). But Svelte + TS + Rust means two toolchains, the delta protocol, contract generation and JS license scanning. Windows cross-build is simpler (no shaders). |
| **UI polish (×1)** | **4.** shadcn-style components, dock, tabs, command palette, virtual tree/table, themes. Fewer ready-made editor niceties than CodeMirror. | **5.** Unlimited CSS polish, CodeMirror's mature editor UX. |
| **Weighted total** | **4.5** (27/6) | **3.3** (20/6) |

---

## 8. Exact Cargo lines that compiled (Linux debug in Docker, Windows MSVC debug and release via cargo-xwin)

```toml
# rust-toolchain.toml
[toolchain]
channel = "1.100.1"          # 1.98.1 fails: gpui-macros 0.3.0 uses unstable-in-1.98 `str::trim_prefix`

# Cargo.toml
[dependencies]
gpui-kit = { version = "=1.0.0", features = ["tree-sitter-elixir"] }
gpui_platform = { version = "=0.3.0", features = ["x11", "wayland"] }   # gpui-kit enables x11 only
tree-sitter-heex = "=0.8.1"                                            # MIT; ~H injection
```

Exact error on 1.98.1:
```
error[E0658]: use of unstable library feature `trim_prefix_suffix`
   --> gpui-macros-0.3.0/src/derive_inspector_reflection.rs:169:29
```

Minimal app (compiles; renders on Linux):
```rust
use gpui_kit::component::highlighter::{GrammarConfig, LanguageRegistry};
use gpui_kit::component::input::{Editor, EditorState};
use gpui_kit::*;

struct Hello { editor: Entity<EditorState> }
impl Render for Hello {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().size_full().p_2().child(Editor::new(&self.editor).h_full())
    }
}
fn main() {
    gpui_kit::application().with_assets(gpui_kit::assets::Assets).run(|cx| {
        gpui_kit::init(cx);
        LanguageRegistry::singleton().register("heex", &GrammarConfig::new(
            "heex", tree_sitter_heex::LANGUAGE.into(), vec![],
            tree_sitter_heex::HIGHLIGHTS_QUERY, tree_sitter_heex::INJECTIONS_QUERY, ""));
        gpui_kit::open_window(WindowOptions::default(), cx, |window, cx| {
            let editor = cx.new(|cx| EditorState::new(window, cx).language("elixir").default_value(SNIPPET));
            cx.new(|_| Hello { editor })
        }).detach_and_log_err(cx);
    });
}
```

---

## 9. Blockers and follow-ups

1. **Toolchain bump to 1.100.1**: `rust-toolchain.toml`, workspace `rust-version`, `demo.yml` and `ci.yml`. Installed locally with `rustup toolchain install 1.100.1 --profile minimal` (rustup also self-updated 1.29.1 → 1.29.4).
2. **Windows exe must be built on a Windows runner** until vendored `.cso` shaders exist (§1.4).
3. **Linux dev packages missing on the host.** Build in Docker or install the packages listed in §2.
4. **`deny.toml`** needs `0BSD`, `CC0-1.0` and `BSL-1.0` (or exceptions).
5. A-04 measurements are still owed: 50k/200k-line files, `edit.input`, `mem.idle`/`launch.cold` on real GPUs, IME, screen readers, Wayland.
