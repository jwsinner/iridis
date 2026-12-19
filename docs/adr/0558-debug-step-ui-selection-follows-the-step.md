# 0558 — Step UI: the selection follows the step, into the process it continued in

**Status:** accepted
**Date:** 2026-12-19 · **Decided by:** implementing agent for DBG-10, under spec §13.0 · **Tickets:** DBG-10 (on DBG-04) · **Related:** ADRs 0550, 0556, 0563, 0566

## Context
- DBG-04 added steps (over, into, out, run to cursor) to the engine and the host
  (`DebugSession::step_over/step_into/step_out/run_to`). It also added a `stepping` set to
  the snapshot, `StopReason::Step` with `StepInfo`, and STEP_CONTINUED. That event fires
  when a Step Into goes into another process, such as a GenServer call.
- A process running a step is not paused, so it leaves `snapshot.paused`. ADR 0556's rule
  ("the selected process resumed: select the newest stop") would move the selection
  somewhere else in the middle of a step.
- The ticket asks for a "continued in <process>" hint when a step continues in another
  process, and for that process to be selected.

## Research
- IntelliJ keeps the stepping thread selected while it runs. It shows "Running" in the
  frames list, and the frames come back when the step ends.
- Xcode also keeps the selection and greys the variables view while the thread runs.
- No debugger we know follows a step into another thread or process by itself; IntelliJ
  needs a breakpoint in the other thread. Following GenServer calls is specific to the
  BEAM, and ADR 0563 made the engine report it.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. Keep the selection on a stepping process; show "Running Step Over…" in the stack; select its next stop; on STEP_CONTINUED select the process it continued in, with a notice and a "from step" badge** | One lookup in `stepping` per snapshot | The user's step stays the focus, including across processes | IntelliJ's behaviour, plus the BEAM case | — |
| B. ADR 0556 unchanged: the selection moves to the newest stop | — | A step can land the user in an unrelated process | Confusing | — |
| C. Select the continued-in process only when the user clicks the notice | — | One more click on every GenServer step | — | — |

## Decision
- **A.**
  - `DebugService::changed` keeps `sel` while `snapshot.stepping(sel)` is `Some`. The
    stack column then reads "Running Step Over: it pauses at the next line." (and the same
    for Into, Out and Run to Cursor). Variables and the step buttons wait for the stop.
  - The next stop of the selected process is followed, as before.
  - A fresh stop whose pid is the selected stepping entry's `continued_in` takes the
    selection. A notice says "Step Into continued in Shop.Cart.handle_call/3: it handles
    the call", and the row shows a "from step" badge. `continued_from` keeps the process
    the step started in.
  - Process rows of step stops use the step icon in the info colour instead of the pause
    icon. The tooltip says "Paused after Step Over" (or Into, Out, at the cursor).
- The step buttons, F7/F8/Shift+F8 and Alt+F9 are enabled by the engine's `step` and
  `run_to_cursor` features (ADR 0550) and a selected paused process. Otherwise the action
  explains why: an older engine, no paused process, or a step still running.
- Run to Cursor is in the editor context menu after C-19's Refactor items ("Toggle
  Breakpoint", "Run to Cursor"), on Alt+F9, in the palette and on the toolbar.
- A clear answered with `kept => in_use | linger` (ADR 0561) is a success. The host treats
  it as cleared, and the UI shows no error.

## How to overrule
- B: drop the `stepping(h).is_none()` condition in `changed`.
- C: drop the `into_other` arm, so only the notice remains.
