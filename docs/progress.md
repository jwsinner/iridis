# Progress log

Running log of ticket work, decisions and deviations, newest first.

## 2026-12-18

- **A-01** repository skeleton: Cargo workspace with the §4 crates, pinned toolchain,
  `justfile`, `deny.toml`, hot-crate clippy rules (ADR 0006), CODEOWNERS, capability matrix
  skeleton rendered by `cargo xtask matrix`, CI (ADR 0005). spec and tickets moved to `docs/spec/`.

- **Frontend research** (docs/research/frontend-gpui-windows.md) → ADR 0003 (GPUI + gpui-kit,
  provisional), ADR 0020 (Rust 1.100.1), ADR 0021 (license additions).
- **A-07** merged: `ide-proc` with own PTY layer (openpty/ConPTY), process groups/sessions and
  Job Objects, graceful→forced stop, leak checks sparing epmd, priority control, job records,
  bounded output ring (ADR 0011). Linux: 14 integration + Elixir tests (real epmd, iex BREAK
  menu) pass. Windows/macOS: compile- and clippy-clean; tests run in cross-os CI.
  Open: Linux can't restore priority without RLIMIT_NICE (C-05 to handle); Unix trees survive an
  IDE crash; Phoenix-watcher acceptance test waits for the A-03 fixture.
