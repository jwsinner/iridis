# 0003 — Frontend: GPUI with gpui-kit (provisional until A-04's measurements)

**Status:** accepted: confirmed by Gate A (ADR 0004), with unmeasured items tracked there  
**Date:** 2026-12-18 · **Decided by:** lead agent (Claude) under spec §13.0 (A-06 was a founder decision; §13.0 delegates it) · **Tickets:** A-04, A-05, A-06

## Context
tickets.md T1 replaced spec 0.4's confirmed Tauri + Svelte + CodeMirror stack with a
measured choice: spike GPUI first (A-04), Tauri only if GPUI fails a P0 item (A-05), then
decide (A-06). The first session's demo (ADR 0007) needs a frontend chosen now.

## Research
Full findings: [docs/research/frontend-gpui-windows.md](../research/frontend-gpui-windows.md).
- gpui 0.3.0 (crates.io) moved platform backends into `gpui_platform*` crates; `gpui-kit`
  1.0.0 pins a matching set of gpui, gpui-component 1.0 and platform crates.
- A hello app with gpui-kit's code editor **compiled and rendered on Linux** (Xvfb in Docker):
  tree-sitter Elixir highlighting, line numbers, indent guides; HEEx `~H` injection works after
  registering `tree-sitter-heex` (screenshot in docs/research/img/).
- The Windows release build needs `fxc.exe` (Windows SDK) for D3D11 shaders: build on a
  hosted Windows runner, or vendor precompiled shaders to cross-build from Linux later.
- No GPL/LGPL/AGPL crates in the graph on any target; three extra permissive licenses (ADR 0021).
- Unmeasured so far: 50k/200k-line files, `edit.input`, `mem.idle`, `launch.cold` on real
  GPUs, IME, screen readers, Wayland.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| A. GPUI 0.3 + gpui-kit 1.0 | Native GPU renderer, one process, editor and core share memory; no IPC on the keystroke path; 29.7 MB release exe | One language, compiler-checked UI, Elixir+HEEx highlighting in ~30 lines; costs: Rust ≥ 1.100, pre-1.0 API churn, Windows shader step | shadcn-style components, dock, tabs, palette, virtual tree; fewer editor niceties than CodeMirror | Upstream priorities set by Zed; editor keeps its own text copy |
| B. Tauri 2 + Svelte + CodeMirror 6 (spec 0.4) | WebView2/WebKitGTK memory and latency; document-delta IPC per keystroke; WebKitGTK the weakest Linux path | Mature web tooling, lezer-elixir; but two languages, contract generation, delta protocol, JS license scanning | Best: CSS and CodeMirror's mature editor UX | Webview behavior differs per OS |
| C. Other native Rust GUI (egui, iced, Slint) | Good | No code editor component of comparable maturity: we'd build one (the risk the spec warns about in §12) | Weaker | Multi-year editor work |

Weighted (performance ×3, devx ×2, polish ×1): A 4.5, B 3.3.

## Decision
Option A, `gpui-kit = "=1.0.0"` with `tree-sitter-elixir`, plus `tree-sitter-heex` for `~H`.
The demo's GUI lives in `crates/ide-ui` (binary `iridis`). Windows builds run on the hosted
`windows-2025` runner until shaders are vendored.

## Reasoning
Performance is the first priority and GPUI wins it structurally: no webview process, no
serialization between the editor and the document/index crates, GPU text rendering. It also
removes whole subsystems from the spec (document-delta protocol, UI↔host contract generation,
Lezer/tree-sitter conformance), which is a developer-experience gain larger than the cost of
GPUI's churn. UI polish is the only criterion Tauri wins, and it's the lowest priority.

## Consequences
- Spec 0.5 edits per tickets.md §8 (GPUI branch): drop the delta protocol, contract
  generation and Lezer; highlighting via tree-sitter in Rust; HexDocs in the system browser.
- A-04 still owes its measurements (list above). If a P0 item fails and can't be fixed, A-05
  runs and this record is revisited.
- The editor component owns its text buffer; integrating `ide-doc` as the canonical store is a
  B-01/B-02 design question (record it there).

## How to overrule
Mark this superseded and run A-05: the core crates are UI-independent (T9), so only
`crates/ide-ui` is replaced.
