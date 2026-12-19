# 0560 — Step semantics: process-scoped temporary lines, depth from the breakpoint frame

**Status:** accepted  
**Date:** 2026-12-19 · **Decided by:** implementing agent for DBG-04, under spec §13.0 · **Tickets:** DBG-04 · **Related:** ADRs 0491, 0492, 0520–0526, 0561–0566

## Context
OTP 29's `erl_debugger` has line breakpoints and stack reads but no step primitive. ADR 0492
planned steps as temporary breakpoints scoped to the stepping process. The founder's bar is
a state-of-the-art debugger. Stepping one process must never pause any other process:
Phoenix keeps serving while a request is stepped.

Two facts were measured on OTP 29.2 (scratch harness, then the gated test):

- `erl_debugger:stack_frames/2` numbers frames from the **bottom** of the stack. The
  `<breakpoint>` pseudo-frame's number is a consistent logical depth of the code that hit
  the line. This holds on lines where the function has not allocated its frame yet
  (`frame_size => none`).
- Tail calls replace the frame, as on the BEAM. A step over the last line of a function
  that tail-calls lands in the callee's caller.

## Decision
- **Only a paused process steps.** STEP and RUN_TO need a process the engine paused,
  otherwise NOT_PAUSED. The step resumes only that process. Every other process, paused or
  running, is untouched.
- **Depth** is the `<breakpoint>` frame's number. D0 is the stopped process's depth when
  the step starts. At each hit of a step line, the stepping process's depth is read again
  (one suspended stack walk without values).
- **Step lines.** The *family* of a function is its `def` plus the funs lifted from it
  (`-f/1-fun-0-`, comprehension bodies, `with` else clauses). Its lines come from the line
  table (`iridis_dbg_table:family_lines/2`). The four kinds:

  | Kind | Lines | Stops at |
  |---|---|---|
  | over | the current family plus the families of the instrumented caller frames | a hit with depth ≤ D0 |
  | out | the same lines as over | a hit with depth < D0 |
  | into | the over lines (depth ≤ D0) plus the current family and the call targets of the line (ADR 0562), at any depth | the first hit |
  | run to | one resolved line | its first hit, at any depth |

- **What ends a step.**
  - The step's stop: STOPPED with `reason => step` and `step => #{kind, from, t_step}`.
  - A user breakpoint the process hits on the way. That is a normal breakpoint stop, and
    the step ends.
  - CONTINUE on the stepping process cancels the step. STEP_ENDED `#{pid, reason =>
    cancelled}` is sent, and the answer has `step_cancelled => true`.
  - The process's exit: PROCESS_EXITED with `stepping => true`.
- **No stop otherwise.** A step that never reaches one of its lines leaves the process
  running and "stepping". The engine never guesses a stop in code it did not instrument.
  An example is a GenServer stepped over its last callback line: it stops at its next
  `handle_call`, like debugpy's justMyCode. The UI shows the process as stepping, and
  Continue cancels the step.
- **Run to cursor** resolves the line like a breakpoint (moved lines included). It
  instruments the module first if needed. That follows ADR 0523's rules, not the step
  policy: the user chose the line. On a line no
  function covers, the answer is `status => unverified, reason`, and the process stays
  paused.

## Consequences
- Stepping costs one stack walk per hit of a step line by the stepping process. Hits by
  other processes are filtered by pid and resumed at once, as scoped breakpoints already
  are (counted in `filtered`).
- Lines without line metadata belong to the compiler's choice (DBG-06's concern). A bare
  2-tuple literal (`{:names, names}`) is filed under the `def` line, so a step "returns" to
  the `def` line. A pipeline marks its outer call's line before the inner call's line, so
  a step into `Catalog.list_products/0` stops at line 28 first, then at 27. The fixture
  avoids the first case. The gated tests record the second.

## How to overrule
If OTP grows native step primitives (`erl_debugger` stepping), replace the temporary lines
with them and keep the request and event shapes.
