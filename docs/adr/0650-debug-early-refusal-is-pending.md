# 0650 — A breakpoint the VM refuses before the app is up is pending, not an error

**Status:** accepted
**Date:** 2026-12-22 · **Decided by:** implementing agent for DBG-13, under spec §13.0 · **Tickets:** DBG-13 · **Related:** ADRs 0532, 0551, 0601

## Context
At Debug start the status bar briefly showed "Debugger: no such module on the code path".
The IDE sends its breakpoints as soon as the helper connects, while Mix is still
booting. The engine refuses a breakpoint in a module that is not on the code path yet
(`BREAKPOINT_SET` → `E_NOT_FOUND`, 0x8001). DBG-10 already sends failed breakpoints again
on `ModulesChanged` (the app is up), so the breakpoint works a moment later. The refusal
still went to `last_error`, which the UI shows as a status notice. It was seen with a
message-scoped breakpoint (ADR 0601), but any breakpoint set before Debug does the same.

## Research
- **VS Code:** a breakpoint the adapter cannot bind yet is drawn hollow ("unverified")
  with the adapter's message in its hover. Nothing is shown in the status bar.
- **IntelliJ:** a breakpoint in a class that is not loaded yet is plain until the class
  loads. It is marked invalid only if the class loads and has no such line.
- **The engine cannot tell "not yet" from "never"** at the time of the request: it knows
  only what is loaded. The host knows whether the app is up: `ModulesChanged` arrives
  once the runtime reports it ready (`workspace_glue`, `RuntimeEvent::Ready`).

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. Host: a `NOT_FOUND` refusal before the first `ModulesChanged` of the link is `Resolved { Pending, reason: "not_on_code_path" }`; no `last_error`; sent again on `ModulesChanged` like a failure** | Nothing new on the wire | No false alarm; a real error after the app is up is still shown | The gutter shows it pending, with "The app is still starting…" in the hover | A module that never loads stays pending until `ModulesChanged`, then fails as before |
| B. Engine: answer `BREAKPOINT_SET_PENDING` (as for test runs, ADR 0611) | A capture table entry per refused breakpoint | Same | Same | Changes the protocol for an app whose modules are all on disk |
| C. UI: drop "no such module" notices for a few seconds after Debug | — | Hides real errors in that window | — | Time-based, flaky under load |

## Decision
- **A.** `DebugModel` keeps `app_up` per link (false on bind, true at the first
  `Command::ModulesChanged`).
- While connected and `!app_up`, a `SetBp` refused with `NOT_FOUND` becomes
  `BpState::Resolved { status: Pending, line: None, reason: Some(NOT_ON_CODE_PATH) }`,
  and `last_error` is not set.
- `ModulesChanged` sends again every `Failed` breakpoint and every one that
  `waits_for_code_path()`. A refusal after that is an error as before.
- The UI's reason text: "The app is still starting; the breakpoint arms once its module
  is on the code path".

## Consequences
- Test: `session.rs` `an_early_refusal_is_pending_and_sent_again_on_modules_changed`
  (fake helper; a message-scoped and a plain breakpoint).
- A breakpoint in a file whose module is never compiled is shown pending until the app is
  up, then failed with the engine's message.

## How to overrule
Pick B: the engine's `with_module` would answer `BREAKPOINT_SET_PENDING` for an unknown
module, and the host would drop the `early` branch in `DebugModel::failed`.
