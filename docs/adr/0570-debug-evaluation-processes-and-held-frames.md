# 0570 — Evaluation runs in its own process; the stop's reader holds the frame

**Status:** accepted  
**Date:** 2026-12-19 · **Decided by:** implementing agent for DBG-05, under spec §13.0 · **Tickets:** DBG-05 · **Related:** ADRs 0492, 0524, 0526, 0571–0574

## Context
DBG-05 evaluates Elixir in a paused frame (evaluate, watches, conditions, log points). The
paused process must not run anything: its reductions must not change. User code may hang,
raise, or call the paused process. C-20 (evaluate in the running app) wants the same
engine.

## Decision
- **One new process per expression**, spawned by the agent, never the paused process or
  the agent. It gets the binding, compiles the expression into a fun of exactly the
  variables it reads, runs it, and answers. The agent kills it at its deadline (EVALUATE
  5 s by default, at most 60 s; a condition 1 s). An evaluator that answered stays alive
  as the result's *keeper* for VALUE pages until the process resumes (64 per process).
- **Held frames.** Reading a frame suspends the process, and a suspend/resume pair costs
  the suspended process one reduction (measured: 12 → 13 per pair on OTP 29;
  `erl_debugger:stack_frames/2` refuses an unsuspended process). So the reader that copied
  the frame for the STOPPED event (or a FRAMES request) stays alive while the process is
  paused and serves bindings and variable pages from its copy. Only a value larger than
  the copy's bound (64 K words) is read again from the process. The holder exits on
  resume, exit, detach, or with the agent.
- **Separable engine.** `iridis_dbg_eval` knows no frame or transport. `eval/3` (source,
  binding, `#{file, module, line, timeout, secret}`) is the whole thing in a new process;
  `prepare/2`, `env/3`, `compile/3`, `run/2`, `secrets/1`, `redact/2` are the parts the
  agent uses. OTP and Elixir's public `Code`/`Macro`/`Exception` only (ADR 0526).
- The atom rule holds: the helper never turns text into atoms; Elixir's parser creates the
  atoms the user typed, and that runs only in trusted projects (ADR 0573).

## Consequences
- Acceptance: `values_elixir.rs` reads the paused controller process's `reductions` before
  and after six evaluations, a watch and a VALUE page: equal.
- A value above 64 K words that an expression reads costs one reduction (one suspension).
- C-20 calls `iridis_dbg_eval:eval/3` with its own binding.
