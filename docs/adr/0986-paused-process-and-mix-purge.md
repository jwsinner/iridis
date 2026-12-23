# 0986 — A process paused across reloads: the first reload keeps it, the second ends it; documented, not changed

**Status:** accepted
**Date:** 2026-12-23 · **Decided by:** hardening batch C agent, under spec §13.0 · **Tickets:** DBG-09 (hardening) · **Related:** ADRs 0914, 0915

## Context
DBG-09's "Not done" says: "Mix's purge on reload kills a process paused in the old code of
the reloaded module (as before DBG-09)". The hardening batch was asked to research this,
decide, and fix it if the fix is contained.

## Research
- **Mix.** Read in `Mix.Compilers.Elixir` in Elixir 1.18.4, 1.19.7 and 1.20.5 (the same
  in all three). A stale module goes through `remove_and_purge/2`: the `.beam` is deleted,
  then `:code.purge(m)` and `:code.delete(m)` run if the module is loaded. This happens
  while Mix works out what is stale, **before** any file compiles, so before the first
  compiler-tracer event. The Phoenix code reloader and IEx `recompile` go through the same
  compiler.
- **The BEAM.** `code:purge/1` kills every process still running the module's *old* code,
  with an untrappable `kill`. `code:delete/1` turns the current code into old code.
- **What happens to a paused process.** Measured on OTP 29.2 with Mix's exact calls, on a
  process blocked in a module's code (a paused process is blocked in a `receive` in the
  instrumented copy):
  1. First reload. `purge` returns `false` (there is no old code) and the process lives.
     `delete` turns its code into old code. The next call loads the new `.beam` (Mix's
     lazy load), and the process is still alive, running the old code.
  2. Second reload of the same module while the process has not left the old code (still
     paused, or resumed but still in a local loop). `purge` returns `true` and the process
     is dead.

  So the first reload never kills a paused process. The second one does, unless the
  process has already left the old code.
- **DBG-09 already avoids making this worse.** Its own loads use `code:soft_purge/1` only.
  When old code is still in use, the re-instrumenting is `{pending, Pids}` and retried
  each second (ADR 0914). Between the two reloads the new code therefore runs without
  instrumentation. The engine reports the paused process in INSTRUMENT_PENDING (0x0405),
  which the session model keeps; the Debug view does not show it yet.
- **Hooks.** None of these runs before Mix's purge:
  - the compiler tracer, which starts at the first file;
  - `@after_compile`;
  - the code server (`code:purge/1` goes to `erts_code_purger`, which cannot be
    intercepted without patching `kernel`).

  `kill` cannot be trapped, and a process cannot move from old code to new code from the
  outside.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| A. Block Mix's compile while a process is paused in a stale module | — | A save during a pause would hang the request that triggers the reload until Resume | — | No hook before the purge: it would need a patched `Mix.Compilers.Elixir` or a code-server wrapper inside the user's VM |
| B. Keep a "shadow" of the old code so the second purge finds nothing | — | — | — | The BEAM holds two versions per module, so there is nowhere to keep a third |
| C. Warn in the Debug view after the first reload ("this process runs replaced code; the next reload of M ends it") | None | Tells the user before it happens | A new notice | A new feature (a new event and a new UI state), not a hardening fix |
| **D. Document it precisely (when it happens, how to avoid it)** | None | The user knows to resume before saving the module a second time | — | — |

## Decision
- **D**. The limitation is reworded in progress.md and the known limitations:
  > A process paused in a module survives the first reload of that module (it keeps the old
  > code). A second reload of the same module while it is still paused, or still in the old
  > code, ends it: Mix purges old code with `code:purge/1`. Resume before saving that module
  > again.
- **C** is recorded as a follow-up for DBG-09. The engine already knows which processes
  hold old code: INSTRUMENT_PENDING (0x0405) lists their pids.

## Consequences
- No code change. The behaviour is the same as before DBG-09, and it comes from Mix and the
  BEAM, not from the debugger.
- A process that is not paused but runs a local loop in the module (`loop() -> … loop()`)
  ends the same way on the second reload, with or without the debugger. That is ordinary
  BEAM hot-code loading.

## How to overrule
Ask for C as a ticket. The pids are already in `iridis_dbg_compile:old_code_pids/1`. The
work is an event that names the module and the paused process, and a line in the paused
process's frame header.
