# 0871 — Pipeline stages: an Erlang-forms rewrite binds each stage's result to a temporary

**Status:** accepted
**Date:** 2026-12-23 · **Decided by:** implementing agent for DBG-06, under spec §13.0 · **Tickets:** DBG-06 · **Related:** ADRs 0492, 0570, 0870, 0878, 0880

## Context
DBG-06 asks for each stage of a pipeline to be a stop with its input and output values, the
evaluation order kept, no new warnings, and the choice between rewriting the Erlang forms
(binding each stage to a temporary) and rewriting the Elixir AST the way `IEx.Pry` does,
through `:elixir_erl`. It must work on Elixir 1.19.7 (OTP 27/28) and 1.20.5 (OTP 28/29).

## Research
- **Both chunks have the pipes expanded.** `elixir_v1` debug info holds the expanded
  Elixir AST: `a |> f() |> g(x)` is already `g(f(a), x)`; nothing marks a pipe. The
  `erlang_v1` forms are the same nest of calls. So neither route sees `|>` itself; both
  must recognise a pipe from positions.
- **Positions.** A call's annotation is `{Line, Column}` of the function name (the stage);
  its first argument starts *before* it in a pipe (`list` on line 54 is the first argument
  of `Enum.map` on line 55) and after it in a nested call (`f(g(x))`). Elixir literals have
  no metadata, so a literal first argument has no position; operators (`|> Kernel.+(1)`)
  and `Access.get` from `m[:k]` need care (a `[` follows its subject on the same line).
  Measured identical on 1.19.7 and 1.20.5 for every construct in the lab (pipelines in
  bodies, arguments, `case` heads, one-line pipelines, pipes into `case`, captures, `fn`).
- **The AST route** would re-expand the module's `elixir_v1` AST, rewrite it, and compile
  it with `:elixir_erl.compile/…` or `Module.create`. `elixir_erl`'s entry points are
  private API (undocumented, free to change in any release); the expanded AST has versioned variables
  that must match the compiler's own counters; `IEx.Pry` only needs a binding at one line
  (`binding()`), not new variables. It would also run the Elixir compiler (tens of ms on
  CoreComponents) on every instrument.
- **Temporaries and `beam_debug_stack`.** The debug copy is compiled with
  `beam_debug_stack` (ADR 0492), so a temporary stays readable after its last use: at the
  stop on stage 4 the values of stages 1–3 are still in the frame.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. Erlang-forms rewrite: `T0 = head, T1 = s1(T0, …), …, Tk` (chosen)** | No Elixir compile; the whole pass is 0.4–0.7 ms a module (ADR 0881) | One stop per stage line, values of every finished stage | Values per stage inline and in Variables | A position heuristic decides what a stage is |
| B. Elixir-AST rewrite through `:elixir_erl`, IEx.Pry-style | An Elixir expansion and compile per instrument (estimated tens of ms on a large module; not built) | Same stops | Same | Private `elixir_erl` API may differ per version; versioned variables must be re-counted |
| C. Trace the stage calls (`erlang:trace` call/return) | Per-call cost for every process | No stop per stage, values only | Values only after the fact | Tracing other processes; no step |

## Decision
**A.** In `iridis_dbg_lines`:
- **A stage** is a call that is not `generated`, whose callee is an identifier-named
  function (remote or local), a `fn`, or a variable (`f.()`); `Access.get` only when its
  subject starts on an earlier line; and whose first argument starts before the call
  (`starts_before`: an earlier line, or the same line and an earlier column; generated and
  line-0 annotations do not count). A `case` is a stage when its subject starts before it
  and it is not an `if`/`cond`'s generated case. A chain of stages ending at the outermost
  call is the pipeline.
- **The rewrite** is a block: `T0 = Head` (only when the head is not a variable or a
  literal), then `Ti = Stage_i(T(i-1), Args…)` for each stage, then `Tk`. Each stage's other
  arguments are rewritten as usual and stay after its input: the original evaluation order
  (head, then stage 1's other arguments, then the call, …). Temporaries are
  `_iridis@p1`…`_iridis@p64`, literal atoms (no atom is made at run time), a fresh pool per
  source function; a pipeline that would need more than what is left stays nested (its
  lines are still the compiler's). The `_` prefix keeps the compiler from warning about a
  temporary nobody reads.
- **Recorded** per source function: temporary → `#{stage, stages, line, head, label}`
  (`label`: `Enum.map`, `:lists.reverse`, a local name, `fn`, `case`; `value` for a head that
  is no call). The agent names them on the wire (ADR 0878).

## Consequences
- 4-stage acceptance (`lines_elixir.rs`): stepping `stages/1` stops on 152, 153, 154, 155,
  157 and shows 1, 2, 3, then 4 stage values.
- Not a stage: an operator stage (`|> Kernel.+(1)` compiles to `+`), a stage whose input
  is a literal with no position (`:a |> f()` on one line with `f`), stages of a one-line
  pipeline (they share a line: one stop, but their values are still recorded).
- `Access.get(m, :k)` with `m` on the same line is never mistaken for a stage; a lab
  module of look-alikes (`&&`, `=~`, `m.field`, `m[:k]`, string interpolation, nested
  calls, calls whose first argument is on the same line) gives no stage, and the phoenix
  fixture's suite passes with every module rewritten (ADR 0877).

## How to overrule
Delete the `chain/1` branch in `expr/2` of `iridis_dbg_lines` (pipelines stay as compiled);
ADR 0878's wire field then never appears.
