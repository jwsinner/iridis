# 0870 — Line fidelity is one pass over an Elixir module's Erlang forms, on the debug copy only

**Status:** accepted. Lead note (2026-12-23, DBG-06 merge): no protected file changed. The `goto_line` centring in ADR 0880 applies to every jump, not only debugger stops; accepted as is. The 1.19.7 evidence comes from the semantics lab only, because the gated suites need OTP 29 and 1.19 stops at OTP 28.
**Date:** 2026-12-23 · **Decided by:** implementing agent for DBG-06, under spec §13.0 · **Tickets:** DBG-06 · **Related:** ADRs 0492, 0523, 0570, 0602, 0653, 0871–0881

## Context
The debugger instruments a module on demand from its `debug_info` chunk (ADR 0492):
`elixir_erl` gives Erlang forms, hygiene names are marked (ADR 0570), raise points are
hooked (ADR 0602), `sys_coverage:beam_debug_info/1` puts a `debug_line` before each body
expression and each non-atomic call argument whose line is new in its clause, and the
forms are compiled with `beam_debug_info`. What is breakable is what those `debug_line`s
say. On Elixir code they say too little (measured on the variables fixture before this
ticket): the third stage of a pipeline had no line and the first two came out of order
(55 before 53); a `with … else` clause, a comprehension's body, a pair as a function's
last expression (`{x, y}`) and a body that starts with a literal (`:fizz`) had none; `case`
on the line after `kind =` stopped on the `=` line.

## Decision
- **One pass, `iridis_dbg_lines:rewrite/2`, on the forms**, after the analysis of the
  original forms (`iridis_dbg_table:analyse/1`, so the variables tables are the user's
  code) and before the raise rewrite and `sys_coverage`. Elixir modules only (`elixir_erl`
  backend); Erlang modules are untouched.
- **It only moves lines and adds bindings of new temporaries.** Each change keeps the
  evaluation order: annotations move (a pair to its first element's line), a sub-expression
  is wrapped in a one-expression block (which compiles away), a dropped `generated` atom is
  put in front of a clause body (the compiler removes it, the `debug_line` stays), and a
  pipeline's stages are bound to temporaries in the order they ran (ADR 0871).
- **Per function, never fatal.** A function whose rewrite raises keeps its original forms;
  functions after a `-file` attribute for another file (`location: :keep`) are left as
  they are, as `sys_coverage` leaves them (ADR 0876).
- **Off switch.** The compile option `no_iridis_lines` skips the pass (comparisons and the
  warnings check, ADR 0877).
- The pass reports what it did (`pipes`, `kinds`, `counts`, `lines_us`) in the module's
  analysis; the agent uses it for stage values, the line table and `generated`.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. A forms pass before `sys_coverage` (chosen)** | Measured 0.4–0.7 ms a module (ADR 0881) | Every construct the ticket lists is breakable | — | Heuristics on positions (ADR 0871) |
| B. Post-process `sys_coverage`'s output (insert `debug_line`s afterwards) | Same | Index renumbering, the entry clause, two places to keep right | — | Couples to `sys_coverage` internals |
| C. Recompile from source with a custom Elixir pass | Seconds per module | Needs the project's compile environment | — | Source must match the beam (ADR 0492) |

## Consequences
- The pass is in the 2 MB helper only (OTP code, ADR 0526); it runs only when a module is
  instrumented, so its cost is in `debug.instrument` (ADR 0881).
- Lines that were not breakable before now are: stepping stops on them, and tests that
  listed DBG-04's stops were updated (stepping_elixir `branches`, values_elixir
  `comprehension`).

## How to overrule
Pass `no_iridis_lines` in the agent's instrument options (one line in `iridis_dbg`), or
drop the call in `iridis_dbg_compile:recompile/5`.
