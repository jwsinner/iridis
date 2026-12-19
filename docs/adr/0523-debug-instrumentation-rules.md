# 0523 — Instrumentation rules: only matching disk code, never OTP's own modules, soft purge with pending and retry, restore the exact bytes, re-instrument on reload

**Status:** accepted  
**Date:** 2026-12-19 · **Decided by:** implementing agent for DBG-02, under spec §13.0 (lead agent reviews) · **Tickets:** DBG-02, DBG-04, DBG-09

## Context
ADR 0492 chose instrument-on-demand from the module's own debug chunk. Production needs
rules for the cases the spike did not meet: a `.beam` newer than the loaded code, OTP
modules the agent runs itself, old code that stays in use, and code reloaded by the Phoenix
reloader or C-10 while breakpoints are set.

## Alternatives

**A. The rules below.**
- **Performance:** the only cost is the module's recompile and load (gated test, 11
  modules × 5 rounds at load 14–18: p50 10 ms, p95 42 ms); the MD5 check is a BIF; the 1 s
  tick runs only while something is instrumented, pending or waiting.
- **Developer experience:** never runs different code than the user's; never kills a
  process; breakpoints survive reloads.
- **Other risks:** a process that never leaves old code keeps a load pending (reported with
  its pids).

**B. Instrument whatever is on disk.** A recompiled-but-not-reloaded `.beam` would silently
load new code into the running app. Rejected.

**C. `code:purge/1` when old code is in use.** Kills those processes. Forbidden by ADR 0492
and the founder's bar.

## Decision
**A.** `iridis_dbg_compile`:
- **Refused, with the reason as the breakpoint's `unverified` reason:** `otp_module`
  (anything under `code:root_dir()/lib` or `erts`: the agent, guard and helper run them, so
  a breakpoint there could deadlock the debugger; DBG-04 may add an opt-in),
  `debugger_module` (`iridis_*`), `preloaded`, `cover_compiled`, `no_beam_file`,
  `no_debug_info`, `compile_failed`.
- **`stale_beam`:** the disk beam's module MD5 must equal the loaded code's. Otherwise the
  breakpoint waits (re-tried each tick) until the VM loads the disk code.
- **Load:** `code:soft_purge/1`, then `code:load_binary/3`. `false` or `not_purged` makes the
  operation `pending`: an `instrument_pending` event names up to 16 pids
  (`erlang:check_process_code/2`), the breakpoint shows `pending`, and the tick retries.
- **Restore:** the exact disk bytes read at instrument time are loaded back, and the MD5 is
  checked. If someone else reloaded the module in the meantime, it is left alone.
- **Reload detection:** each tick (and on `modules_changed`, the IDE's "compiled" notice) a
  breakpoint module whose loaded MD5 is no longer ours is re-instrumented from its new
  `.beam`, and every breakpoint in it gets a `breakpoint_resolved` event.
- **Order:** lines are disabled before a restore, so old instrumented code never stops a
  process after the user cleared the breakpoint.

## Consequences
- The acceptance's restore case is the natural one: a paused process holds the old
  instrumented code, so the next load is pending until it is continued, and then succeeds.
