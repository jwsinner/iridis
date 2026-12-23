# 0878 — Stage values reach the host as variables named `|>N` with a `pipe` map

**Status:** accepted
**Date:** 2026-12-23 · **Decided by:** implementing agent for DBG-06, under spec §13.0 · **Tickets:** DBG-06 · **Related:** ADRs 0104, 0550, 0572, 0871, 0880

## Context
The stage temporaries (ADR 0871) are frame variables like any other; the host must show
them as pipeline values, not as variables of the user's code, and nothing else (evaluation,
masking, the variables table) may confuse them with the user's names.

## Decision
- **On the wire** a temporary is a `Var` named `|>N` (N the stage, 0 the head) with
  `pipe => #{stage, stages, line, head, label}`. They follow the frame's variables, sorted
  by pipeline (head line) then stage, and share the frame's 256-variable cap (the user's
  variables first). Additive: an older host shows `|>2` rows as variables (ADR 0104).
- **Feature** `pipeline_stages` in `info`'s `features` (the host's `Feature::PipelineStages`
  already existed, ADR 0550).
- **Not in an evaluation's binding.** `binding_in` leaves them out, so `|>2` cannot be
  named in an expression (it is not Elixir) and conditions see only the user's variables.
  VALUE pages work by the shown name (`ValueTarget::Var { name: "|>2" }`).
- **Masking** uses the stage's label as the name: a stage whose function's name is a
  secret name is masked whole; otherwise the value is masked by key like any other
  (ADR 0572).
- **Host** `Var::stage: Option<Stage {index, count, line, head, label}>`; breakpoints'
  `generated` is decoded alongside (ADR 0876).

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. Variables with a `pipe` map (chosen)** | Part of the same FRAMES/STOPPED read | Old hosts degrade to plain rows | Rows sit with the variables | — |
| B. A separate `stages` list per frame | Same | New decode path | Same | Two caps to manage |
| C. Show the Erlang names (`_iridis@p2`) | — | Confusing | — | Users try to evaluate them |

## Consequences
- `fuzz.rs` and `values.rs` cover the new keys (decode and mutation); `lines_elixir.rs`
  the real values.

## How to overrule
Drop `Pipes` in `iridis_dbg_vars:vars/8` (temporaries are then hidden like compiler
variables).
