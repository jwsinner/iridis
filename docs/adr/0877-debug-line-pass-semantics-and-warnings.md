# 0877 — The line pass changes no result and adds no warning: checked three ways

**Status:** accepted
**Date:** 2026-12-23 · **Decided by:** implementing agent for DBG-06, under spec §13.0 · **Tickets:** DBG-06 · **Related:** ADRs 0870, 0871

## Context
The ticket requires semantics preserved (evaluation order kept, no new warnings) and the
phoenix fixture's test suite passing with every project module instrumented.

## Decision
- **Results.** A lab module (`Lab.Constructs`: pipelines in bodies, arguments, `case`
  heads, one-line and multi-line, clause heads of every kind, `cond`, `if`, `with`,
  comprehensions with filters and reducers, `receive`, `try`, one-line `fn`, `Logger`
  calls, tuple bodies) runs `run_all/0` before and after instrumenting: identical, with
  the same rewrite counts (15 stages, 14 heads, 7 literal bodies, 28 wrapped), on Elixir
  1.20.5/OTP 29.2, 1.19.7/OTP 29.2, 1.20.5/OTP 28.5 and 1.19.7/OTP 28.5. OTP 27 has no
  `sys_coverage:beam_debug_info/1`, so no debug copy can be built there (the debugger needs
  OTP 29 anyway); the pass alone (rewrite, `compile:forms`, load) gives the same results
  and no warning on 1.19.7/OTP 27.3 and 1.18.4/OTP 27.3.
- **Warnings.** `iridis_dbg_compile:debug_warnings(M, Opts)` compiles the debug copy with
  `return_warnings` and loads nothing; with and without `no_iridis_lines` the lists must be
  equal. The pass's temporaries start with `_` and its markers are `generated`, so the
  compiler is silent about them.
- **The suite.** `lines_elixir.rs` copies the shop, prepends to `test/test_helper.exs` a
  prelude that instruments every module of `:shop` (`instrument/2` with
  `beam_debug_stack`, as the agent does) after comparing each module's warnings, and runs
  `mix test` (`MIX_ENV=test`, `HEX_OFFLINE=1`, `+D`). It requires every module
  instrumented, no warning difference, and the suite green.

## Consequences
- Measured on 1.20.5/OTP 29.2: 28 of 28 modules instrumented, no warning difference,
  9 tests passed (ADR 0881 has the numbers per version).
- The prelude is test code only; the fixture is not changed (it is protected).

## How to overrule
None needed; a failure of these checks is a bug in the pass.
