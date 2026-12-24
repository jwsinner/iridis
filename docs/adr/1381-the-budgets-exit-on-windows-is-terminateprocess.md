# 1381 — On Windows the budget's exit at once is `TerminateProcess`, never `ExitProcess`

**Status:** accepted
**Date:** 2026-12-24 · **Decided by:** implementing agent for hardening batch AK, under spec §13.0 · **Tickets:** hardening AK (independent review of batch AI, finding 2) · **Amends:** ADR 1365 (decision 3) · **Related:** ADRs 1300, 1366

## Context
When a system end overruns its 4 s budget, Iridis exits at once (ADR 1365): `_exit` on Unix,
and on Windows `std::process::exit`, which is `ExitProcess`. `ExitProcess` is not the
counterpart of `_exit`. Microsoft's documentation of `ExitProcess` says it ends every other
thread of the process without notice, then calls every loaded DLL's entry point with
`DLL_PROCESS_DETACH`, under the loader lock, and warns that if one of the ended threads held
a lock a DLL's detach code needs, the process deadlocks. The budget fires exactly when the
UI thread is stuck: inside a graphics driver or DXGI call, a network file system's
redirector, a printer or clipboard call. A driver DLL's detach that waits on that lock hangs
the exit, and Windows' end of session then shows "Iridis is preventing you from signing
out" until the user ends it, which is what the budget is meant to prevent.

`TerminateProcess` on the current process ends every thread at once with no DLL
notifications, the documented way to end a process "unconditionally": the same contract as
`_exit`. Rust's `std::process::abort` (`__fastfail`) also skips the detach, but reports a
crash (exit code `0xC0000409`, Windows Error Reporting) and loses the armed exit code.

Verdict: **plausible, Windows only** (by the documentation; a driver lock held by a killed
thread cannot be made on demand, and Windows cannot be run here).

## Decision
1. **`exit_now` on Windows calls `TerminateProcess(GetCurrentProcess(), code)`**, through
   `windows-sys` 0.61.2 with `Win32_System_Threading`, already in the tree through ide-proc
   (same version and feature: no new download; `Cargo.lock` only gains the edge).
2. If Windows ever refused (it does not for the process's own pseudo-handle),
   `std::process::abort()` follows: it still ends without process-detach.
3. Unix keeps `_exit`; other targets keep `std::process::exit`.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. `TerminateProcess` on itself (chosen)** | Immediate | The documented `_exit` equivalent; one `unsafe` call | Sign-out is never held by Iridis past 4 s | None known: no DLL detach, no flush (the last word is written first, ADR 1366) |
| B. Keep `std::process::exit` (`ExitProcess`) | Immediate unless a detach blocks | — | A hang at sign-out when a driver lock was held | The very hang the budget is for |
| C. `std::process::abort` | Immediate | — | Windows Error Reporting may show a crash dialog | Wrong exit code (`0xC0000409`) |
| D. `NtTerminateProcess` from ntdll | Immediate | Undocumented API, its own bindings | — | — |

## Tests
- Windows: xwin clippy of ide-ui with `--all-targets` (the call compiles and passes the
  workspace lints). Founder steps "Review of the system end (hardening AK)" in
  `docs/demo/README-windows.md`: the budget's exit at a sign-out with a stuck share, and the
  log's last line.
- Unix is unchanged: `system_end` tests and crash cases `sigterm-hung-keep`,
  `display-gone-hung-save`, `sigint-again-mid-end` pass.
