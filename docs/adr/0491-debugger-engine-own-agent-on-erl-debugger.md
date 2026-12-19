# 0491 — Debugger engine: our own non-stop agent on `erl_debugger`, OTP 29+; `edb` as a reference only

**Status:** accepted  
**Date:** 2026-12-19 · **Decided by:** implementing agent for DBG-01, under spec §13.0 (lead agent reviews) · **Tickets:** DBG-00, DBG-01, DBG-02

## Context
The research is in ADR 0490, and the measurements are in `docs/perf/dbg-01-spike.md`.

The engine must meet the DBG-00 bar:

- zero cost for code without breakpoints;
- no interpreted modules on the default path;
- the rest of the app keeps running while one process is paused;
- Elixir names for variables;
- BEAM-only features on top.

It must also coexist with the E-phase helper on the same node.

## Alternatives

Scored in priority order (1. performance, 2. developer experience, 3. UI polish).

**A. Our own agent on `erl_debugger`** (Erlang modules in `helper/`, spoken over the framed
channel):

- **Performance:**
  - Non-stop: only the hitting process pauses.
  - Hit → client 0.20–0.23 ms p50 and ≤ 0.39 ms p95. Step 0.85–0.93 ms p50.
  - Instrumentation on demand: only modules that hold breakpoints carry `beam_debug_info`
    (ADR 0492), so the rest of the node runs optimised code.
  - `+D` costs nothing measurable.
- **Developer experience:**
  - Elixir names, one-line funs and pipelines are handled in our own compile pass.
  - Process-scoped breakpoints, mailbox and waiting-callers features (all prototyped).
  - Debug the running Phoenix app without a restart if the IDE started it.
- **UI polish:** we own the events, so the UI gets exactly what it draws: paused-process
  list, Elixir previews, lazy values.
- **Other risks:**
  - We build and maintain stepping, conditions, exceptions and history ourselves.
  - We track an experimental API (mitigation below).

**B. `edb` as the engine** (DAP server, or `edb_core` in-node):

- **Performance:** all-stop at every stop and step. Suspending and resuming every process
  measured 2 ms at 500 processes and 29 ms at 10,000, and the whole app freezes. That fails
  DBG-00 ("the rest of the system runs") and the acceptance (serving other requests).
  Breakpoints need compile-time `beam_debug_info`.
- **Developer experience:**
  - Mature stepping and DAP.
  - No Elixir variable names, pipelines, one-line funs or on-demand instrumentation (only a
    path → module hook).
  - No exception breakpoints yet.
- **UI polish:** DAP's thread model fits all-stop. Non-stop UI would fight it.
- **Other risks:**
  - Apache-2.0, so the licence is fine.
  - One more process and protocol (JSON) between us and the VM.
  - It owns the node's single debugger slot.
  - Its roadmap is Meta's.

**C. `edb_core` as a library under our agent:**

- **Performance:** the same all-stop core. Excluding every process to get non-stop leaves
  only its stepping code in use.
- **Developer experience:** saves writing the stepping code (about 1,400 lines), but we
  would patch its suspension model and add Elixir on top.
- **UI polish:** same as A once wrapped.
- **Other risks:** we would fork or patch it on every OTP change anyway. Its internal
  `-oncall` and eqwalizer conventions would come with it.

**D. `:int`:**

- **Performance:** interpreted modules are many times slower, cannot run NIFs, and cause
  timeouts. That fails "no interpreted modules on the default path".
- **Developer experience:** works on OTP 27/28, and has per-process stepping and bindings.
- **UI polish:** acceptable.
- **Other risks:** the `debugger` app is in OTP and stable, but it is old code.

**E. Hybrid: A on OTP 29+, D on OTP 27/28:**

- **Performance:** A's numbers where it is available.
- **Developer experience:** covers every window cell.
- **UI polish:** two behaviours to explain.
- **Other risks:** two engines to maintain before alpha.

## Decision
We build **A**: our own non-stop agent on `erl_debugger`.

- **Where it lives.** The agent is plain Erlang modules in `helper/` (`iridis_dbg_*`). They
  are loaded with the helper (ADR 0105) and start only on a VM where
  `erl_debugger:supported()` is true and the OTP major is ≥ 29.
- **`edb`:** a **reference only**. We may borrow its techniques, crediting them under
  Apache-2.0 if any code is adapted: stepping by temporary breakpoints over the current and
  caller frames, and step-in targets from `calls` and runtime values. It is not a dependency.
- **`:int` (D) and the hybrid (E):** not in the alpha.
  - On OTP 27/28 the debug actions say why ("Debugging needs OTP 29 or later") and offer the
    C-14 install of Elixir 1.20.5 / OTP 29.2.
  - An `:int` fallback is ticket DBG-12, status `later`. Revisit it if users on older OTP ask.
- **OTP 28 is excluded.** It has the same `erl_debugger` API, but the emulator abort in
  ADR 0490 makes loading debug code unsafe. The gate is a version check, not a probe.
  Re-test each new OTP 28 patch with the reproducer, and lift the gate (with the 28
  `get_debug_info` shape) only if it is fixed.
- **Upstream (2026-12-19):** related to [erlang/otp#10557](https://github.com/erlang/otp/issues/10557), which is closed and fixed for OTP 29 only (maintainer: "I only plan to fix this for OTP 29"). A standalone reproducer and a draft comment are in `docs/upstream/otp-28-beam-debug-info-literal-abort.md`. The OTP 29+ gate stands.
- **Maintenance of the experimental API:**
  - one adapter module per OTP major for `code:get_debug_info/1` and the disassembly table
    (ADR 0492);
  - a gated test (`IRIDIS_ELIXIR_TESTS=1`) that runs the spike's scenario (break, frames,
    step, continue, non-stop) on every toolchain cell with OTP ≥ 29;
  - a capability-matrix row "debugger: native" per cell;
  - each new OTP major is checked against `erl_debugger.erl` before the window moves.
- **Coexistence on the node:**
  - The agent registers as the node's debugger only when the user first debugs. It
    unregisters on detach.
  - If another tool holds the slot (`already_exists`), the IDE says which pid holds it.
  - The E-phase helper is unaffected: read-only operations, separate processes.
  - Debug requests go over the same connection (ADR 0493).
- **Licence:** OTP (Apache-2.0) for `erl_debugger`, `sys_coverage` and `v3_core`. No new
  third-party code.

## Consequences
- DBG-02…DBG-11 (ADR 0495) build A.
- Until the window drops OTP 28, debugging is only available on the 1.20 × OTP 29 cell.
- The toolchain doctor and the debug UI must make the OTP 29 requirement one click away.
- Untested yet: macOS and Windows (`+D` and `erl_debugger` are emulator features and should
  behave the same). DBG-02's acceptance is cross-OS.
