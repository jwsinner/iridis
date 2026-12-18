# 0373 — `cargo xtask check-macos`: type-check and clippy the workspace for macOS on Linux, with stub C tools and no Apple SDK

**Status:** accepted
**Date:** 2026-12-18 · **Decided by:** macOS prep lane (Claude) under spec §13.0 · **Tickets:** macOS test build; tickets.md §3.5 (tier 2 is off: no hosted macOS minutes)

## Context
Development happens on Linux. Hosted macOS CI is off (cost), and the founder's Mac is for
testing, so no macOS compile check has existed. ADR 0301 deferred FSEvents work partly for
that reason. A plain `cargo check --target aarch64-apple-darwin -p ide-ui` fails in
tree-sitter's build script: the `cc` crate passes `-arch arm64 -mmacosx-version-min=11.0`
to the host's gcc. A real cross toolchain would need Apple's SDK headers. The Xcode and SDK
licence allows use only on Apple-branded hardware, so osxcross SDK tarballs and zig's
bundled darwin libc headers are out.

## Research
- **What darwin build scripts need**, from `cargo tree -e normal,build --target
  aarch64-apple-darwin`: only `cc`, for tree-sitter and the three grammars (elixir, heex,
  json). `objc2-*`, `core-foundation-sys` and `security-framework-sys` are plain Rust
  declarations with no build-time header work. `aws-lc`/`ring` are not in the darwin graph
  (ureq uses native-tls there).
- **GPUI.** `gpui_platform_apple`'s `build.rs` wraps its work in
  `#[cfg(any(target_os = "macos", target_os = "ios"))]`. Build scripts are compiled for
  the build host, so on Linux the script does nothing. The crate's
  `include_bytes!(concat!(env!("OUT_DIR"), "/shaders.metallib"))` (or the
  `stitched_shaders.metal` string with `runtime_shaders`) then fails to compile. cbindgen
  and `xcrun metal` never run. Cross-building GPUI from Linux is unsupported upstream, so
  this needs a workaround whatever else is done.
- **`cargo check` doesn't link.** rustc with `--emit=metadata` needs neither the native
  archives the build scripts name nor the system frameworks.
- **The x86_64 std.** `rustup target add x86_64-apple-darwin` is Rust's own standard
  library (MIT/Apache-2.0), not Apple's SDK.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| A. osxcross / zig with darwin headers | Real objects | Heavy setup | — | **Rejected: licence.** The SDK headers may only be used on Apple hardware |
| B. Hosted macOS CI | Real build | Push and wait | — | **Rejected: cost.** The founder approves Actions separately |
| **C. Stub `cc`/`ar` (empty objects, an empty archive; they read nothing), `SDKROOT` pointing at an empty directory, and a `RUSTC_WRAPPER` that creates empty Metal placeholders in `gpui_platform_apple`'s `OUT_DIR`; separate target directory; clippy `-D warnings` on `--workspace --all-targets`, then ide-ui with `macos-runtime-shaders`** | About 1 min cold, seconds incremental | One command, no downloads beyond the Rust std | — | Checks Rust only: no linking, no C or Metal compile, nothing at run time |
| D. `cargo check` only the pure-Rust crates (skip ide-ui and tree-sitter users) | Fast | — | — | Misses ide-ui's macOS code, which is where most macOS differences live |

## Decision
Option C, as `cargo xtask check-macos [--target aarch64-apple-darwin|x86_64-apple-darwin]
[--check] [--skip-runtime-shaders] [--target-dir <dir>]` (`xtask/src/check_macos.rs`).
- The stubs are written to `<target>/check-macos/stub/`, with the outputs in
  `<target>/check-macos`, so nothing built there can reach a real build.
- An existing `RUSTC_WRAPPER` (sccache) is chained through
  `IRIDIS_CHECK_MACOS_INNER_WRAPPER`.
- On a Mac the same command runs without stubs.
- The stubs are unit-tested on Linux: an empty object for a source that doesn't exist, an
  empty archive, placeholders for gpui_platform_apple only.

**Result on main at 8122e43 + this lane:** both darwin targets type-check and are
clippy-clean with `-D warnings`. That covers the whole workspace with all targets (tests
and benches), and ide-ui with `macos-runtime-shaders`. No macOS-specific error or warning
was found. Earlier lanes kept the macOS branches (`ide-proc`'s `proc_pidinfo`, `openpty`,
`PRIO_DARWIN_BG`; the cache paths; the Hex/Expert TLS) correct without a compiler.

## Reasoning
1. **Performance.** Not product-relevant. The check is fast enough to run before every
   merge that touches platform code.
2. **Developer experience.** It turns "unbuilt on macOS" into "type-checked on macOS"
   with no Apple software here and no cost. Its limits are stated in the command's
   output.

## Consequences
- Lanes touching `cfg(target_os = "macos")` code run `cargo xtask check-macos` next to the
  Linux and Windows checks. The lead may add it to `just check` (justfile, not protected).
- Not covered, and so left to the Mac: linking (frameworks, `-lutil` for `openpty`), the
  tree-sitter C code, the Metal shaders, and all run-time behaviour. `cargo xtask demo
  macos` covers those on the founder's Mac (ADR 0374).
- ADR 0301's "no macOS compile check exists" no longer holds for type-checking. FSEvents
  replay still needs run-time testing on a Mac.
