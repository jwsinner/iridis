# 0651 — Raise notices arm a module as it loads (`on_load` trace pattern), not only on the 1 s tick

**Status:** accepted
**Date:** 2026-12-22 · **Decided by:** implementing agent for DBG-13, under spec §13.0 · **Tickets:** DBG-13 · **Related:** ADRs 0602, 0603, 0608 · **Amends:** ADR 0603 ("Re-arming", "A code-load hook")

## Context
Raise notices for uninstrumented project modules (DBG-07) come from the recorder's raise
trace session: `exception_trace` on each module's own raising functions. Trace patterns
are per loaded code, so a module that loads (dev loads lazily) or reloads has none. The
recorder armed new code on a 1 s tick, so a raise in a module loaded less than a second
earlier went unnoticed. The gated test called twice with a sleep to hide it.

## Research
- **`erlang:trace_pattern(on_load, MatchSpec, FlagList)`** (and OTP 27's
  `trace:function(Session, on_load, …)`): "the match specification is applied to all
  functions of modules that are loaded after the call". The loader sets the pattern
  while it loads the module, before any of its code can run. Tried on OTP 29.2 in a
  session: a module loaded by the raising call itself (`Fresh.boom/1`, first call) is
  traced in time.
- **Code-server events:** OTP 29 has no public event or subscription for loads.
  `code:all_loaded/0` and `erlang:loaded/0` are polls. Wrapping the code server or
  `error_handler` would change how the user's app loads code (rejected in ADR 0603).
- **`on_load` takes one pattern for every function of the new module.** It cannot pick
  the raising functions, which need the module's beam analysed (`beam_disasm`, ADR 0602).
- **Costs measured** (OTP 29.2, the shared development machine): loading 102 Mix modules took 40–49 ms with
  the `on_load` pattern and without it, no difference above noise. Untracing a module
  (`{M, '_', '_'}`, false) costs ~80–95 µs.
- **Feedback loop:** the recorder's own calls (the first `beam_disasm` of a module loads
  `beam_disasm`) must not be traced to itself. Excluding the recorder process from the
  session's `call` flag stops that.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. `on_load` with the raise pattern; the module's first event narrows it to its raising functions (or untraces it when it is not the project's); the 1 s tick stays as a backstop** | One event per newly loaded traced module before it is narrowed; ~0.1 ms to untrace | No missed raise after a load or reload | — | Between load and first event, every call of a new module is traced (short) |
| B. A faster tick (100 ms) | 10× the scans (~4 ms/s for 1,300 modules) | Still misses raises within the tick | — | — |
| C. Wrap `error_handler` (undefined-function loads) | — | Misses explicit `code:load_*` and reloads | — | Changes the app's code loading |
| D. Say it cannot be done | — | Raises after lazy loads are missed | — | — |

## Decision
- **A.** `raise_on`: `trace:process(S, all, true, [call, arity])`, the recorder itself
  excluded, then `trace:function(S, on_load, ?RAISE_MS, [local])`, then the tick's
  patterns.
- `raise_mods` is `Module => {MD5, [{F, A}] kept}`. The first `return_from` or
  `exception_from` of code with a new MD5 calls `raise_known/2`: it classifies the module
  (cache, `project_module`, `analyse`) and `raise_narrow/5` untraces it and traces only
  the kept functions. A notice or a return count is taken only for a kept function.
- The tick still narrows project modules whose MD5 changed, for code loaded before the
  session started.

## Consequences
- The gated `beam_elixir` test no longer sleeps or retries. It asserts a notice from the
  first call into a module loaded by that call: 41.1 ms after the command (load ~24–45).
- ADR 0603's limit ("a raise in a module loaded less than a second earlier can go
  unnoticed") no longer holds for raise notices.

## How to overrule
Pick B: drop the `on_load` call in `raise_on/1` and set `TICK_MS` to 100. Notices would
again depend on the tick.
