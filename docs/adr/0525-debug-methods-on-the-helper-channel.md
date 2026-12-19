# 0525 — DEBUG methods on the helper channel: codes 0x0301–0x03FF, events 0x0401–0x04FF, capability bit 6, no atoms from host strings

**Status:** accepted  
**Date:** 2026-12-19 · **Decided by:** implementing agent for DBG-02, under spec §13.0 (lead agent reviews) · **Tickets:** DBG-02, DBG-03

## Context
ADR 0493 chose DEBUG methods on the existing helper connection. DBG-02 needs the concrete
numbers, the capability, the error codes and how host-supplied module names are resolved,
without building DBG-03's typed Rust session. The helper's existing rule is that no host
string becomes an atom, and a gated test audits the helper's imports for atom-making BIFs.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. New ranges next to the existing ones (requests 0x01xx, events 0x02xx): DEBUG requests 0x0301–0x03FF, DEBUG events 0x0401–0x04FF; capability bit 6 (64) only on OTP 29+ with `+D`; INFO gains `debugger => native \| no_plus_d \| otp_too_old \| unavailable`; `ide-runtime` carries raw payloads** | No change to existing traffic | Old IDEs ignore the bit and the key; DBG-03 decodes on top | The IDE can say *why* it cannot debug | — |
| B. A protocol version bump | — | Every old host refuses the new helper | — | Breaks the additive rule (ADR 0104) |

## Decision
**A.**
- **Methods:** `0x0301` DEBUG_INFO (also the attach), `0x0302` BREAKPOINT_SET, `0x0303`
  BREAKPOINT_CLEAR, `0x0304` BREAKPOINT_LIST, `0x0305` CONTINUE, `0x0306` FRAMES, `0x0307`
  PAUSED, `0x0308` DEBUG_DETACH, `0x0309` MODULES_CHANGED.
- **Events:** `0x0401` STOPPED, `0x0402` RESUMED, `0x0403` PROCESS_EXITED, `0x0404`
  BREAKPOINT_RESOLVED, `0x0405` INSTRUMENT_PENDING.
- **Errors:** existing codes plus `0x8007` DEBUGGER_BUSY (detail `#{holder => Pid}`) and
  `0x8008` NOT_PAUSED. Without the capability every DEBUG method is UNKNOWN_METHOD.
- **Payloads:** ETF maps with atom keys, schema version 1, additive changes only
  (`docs/debug-protocol.md`).
- **Module names:** matched by text against `code:all_loaded()`, else read from the `.beam`
  of that name on the code path (`beam_lib:info/1` returns the module's own atom). The
  helper still imports no `binary_to_atom`/`*_existing_atom` (the import audit passes).
- **Rust:** `ide-runtime` gains `CAP_DEBUG`, `RuntimeClient::debug_request` (raw ETF in and
  out) and `RuntimeSession::take_debug_events`; the host advertises the bit. Typed requests,
  never-dropped delivery and writer priority are DBG-03.
- **Helper:** the debug modules are loaded at boot with the others (Mix prunes code paths
  later, ADR 0105), embedded in `BEAMS`, and compiled with OTP 27. On OTP 27/28 they are
  loaded but never run, and nothing calls `erl_debugger`.

## Consequences
- `docs/protocol/runtime-helper.md` points to `docs/debug-protocol.md`.
- `HELPER_VSN` stays 0.2.0: the capability bit is how the IDE detects the debugger.
