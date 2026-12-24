# 1143 — Elixir's own modules and modules with `@on_load` or NIFs are never reloaded for a breakpoint

**Status:** accepted
**Date:** 2026-12-24 · **Decided by:** implementing agent for hardening batch M, under spec §13.0 · **Tickets:** hardening M (IEX-02, IEX-13, IEX-03, IEX-14) · **Related:** ADRs 0490, 0600

## Context
A line breakpoint makes the engine recompile the module with `beam_debug_info` and reload
it (`iridis_dbg_compile.erl`). OTP's own applications were already refused (`otp_module`).
The gated test `debug_rules_elixir.rs` showed two gaps on main:
- **IEX-13 and IEX-03, Elixir's own modules.** A breakpoint in `Enum.count/1` or
  `Logger.enable/1` came back **verified**. Elixir's standard library was reloaded with
  breakpoints, so every caller would stop there, including the debugger's evaluation and
  the IDE's own helpers.
- **IEX-02, `@on_load`.** Reloading a module with an `on_load` function runs it again. In
  a probe, the counter went to 2. When on_load refuses a second load, the reload fails
  (`load_failed`) and leaves the old code, but the side effect has already happened. A
  NIF module's `load_nif` behaves the same way.

## Decision
1. **`elixir_module`**: any module whose beam is under Elixir's installation (the parent of
   `code:lib_dir(elixir)`: elixir, logger, ex_unit, iex, mix, eex) is refused. The text is
   "Elixir's own modules cannot have breakpoints (the debugger and evaluation use them)".
2. **`on_load`**: forms with an `on_load` or `nifs` attribute are refused before any reload,
   with "The module runs code when it loads (@on_load or a NIF): it is not reloaded for a
   breakpoint".
3. **Mocks stay Immune.** A module replaced in memory (Mimic, Mox) has no matching beam
   file and is refused with `no_beam_file`. Its replacement keeps answering.
4. **IEX-14, stale state.** A cleared breakpoint never stops again. After a recompile and
   a reload, the breakpoint is set on the new code and stops there.

The wire protocol is unchanged: both are new values of the existing unverified `reason`.
Older hosts show the reason as text (`docs/debug-protocol.md`).

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. Refuse with a reason** | One path prefix check and one attribute scan, only at set time | The reason shown with the breakpoint, no surprise stops or side effects | Same unverified style as `otp_module` | No line breakpoints in Elixir's own code |
| B. Allow Elixir modules, but skip the debugger's processes | — | Stops in every user process calling `Enum` | — | Floods; the IDE's own helpers use Enum |
| C. Reload on_load modules and warn | — | The side effect still runs | — | Can break NIF modules |
| D. Leave it (main) | — | Enum instrumented; on_load re-run | — | — |

## Tests
`crates/ide-runtime/tests/debug_rules_elixir.rs::what_is_instrumented_and_stale_state`
(gated, OTP 29). On main, with HEAD's compile helper beam:
- the on_load breakpoint gave `("unverified", "load_failed")` with loads 2;
- `Elixir.Enum:716` and `Elixir.Logger:650` gave `("verified", …)`.

Now: `on_load` with loads 1, `elixir_module` for both, the mock `no_beam_file` still
answering `:mock`, a cleared breakpoint never stopping again, and a recompiled module
stopping on its new code (result 200).
