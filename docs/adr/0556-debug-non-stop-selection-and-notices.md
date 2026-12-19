# 0556 — Non-stop: the first stop is selected, later ones are announced; slots for raise and crash

**Status:** accepted
**Date:** 2026-12-19 · **Decided by:** implementing agent for DBG-10, under spec §13.0 · **Tickets:** DBG-10 (DBG-07 fills raise and crash) · **Related:** ADR 0532

## Context
- The BEAM engine is non-stop. Each process that hits a breakpoint pauses alone, and the
  rest of the app keeps serving, so many processes can be paused at once.
- The ticket asks for "process paused" notifications when the paused process is not the
  selected one. It also asks for a slot for raise and crash events.

## Research
- IntelliJ moves the editor to a new stop only when no thread is selected. Otherwise it
  shows a balloon ("Breakpoint reached in thread X") and marks the thread in the list.
- VS Code's call stack view lists every paused thread and keeps the focus on the one the
  user picked.
- Jumping the editor on every stop makes a request storm unreadable. With 200 concurrent
  requests paused, that would be 200 jumps.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. Keep the selection; announce the others (status bar, a strip in the panel, the tab badge, an unseen dot); follow the selected process when it stops again** | One diff per snapshot | The user stays where they are | IntelliJ's behaviour | — |
| B. Always follow the newest stop | Same | The editor jumps under the user | — | Storms |
| C. A toast per stop | Same | Noisy | — | Storms |

## Decision
- **A.**
  - `DebugService::changed` diffs each published snapshot against the one before. A stop
    is identified by (pid, stop pointer), so a process that stops again counts as fresh.
  - The first stop is selected. Its frame source opens, and the panel comes up.
  - A later stop of another process is announced in three places: a status-bar notice
    ("DelegatingHandler.init/1 paused at line 9 · 2 paused"), the panel's notice strip
    (click to select), and a dot on its row until it is selected.
  - A stop of the selected process (a later breakpoint) is followed.
  - When the selected process resumes, the most recently paused remaining process is
    selected.
- `NoticeKind` has `Paused`, `Raised` and `Crashed`. The last two are drawn with their own
  icons and wait for DBG-07's events.
- While anything is paused, a 1 s tick redraws the panel so the "paused for" times stay
  current. The tick stops when nothing is paused.

## How to overrule
Pick B by selecting every fresh stop in `changed`.
