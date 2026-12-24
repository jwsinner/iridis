# 1283 — One way of leaving at a time

**Status:** accepted
**Date:** 2026-12-24 · **Decided by:** implementing agent for hardening batch AA, under spec §13.0 · **Tickets:** hardening AA (review of batches X and Y, finding 5) · **Amends:** ADR 1250 · **Related:** ADRs 1230, 1280

## Context
ADR 1250's ways of leaving (Quit, the window's ×, Open Folder, Refresh Project) each
count what would end and ask. Nothing stopped a second one while the first was counting or
asking: Ctrl+Q, then the window's ×, gave two dialogs, one over the other; each repeat
wrote the session (`write_session(true)`) and waited for saves in flight
(`settle_saves_blocking`) on the UI thread again; Open Folder while the quit question was
open stacked a third. The answers of the lower dialogs then acted on a state the upper
one had changed.

## Decision
- The workspace keeps the way of leaving under way (`LeaveGuard`): counting (since when),
  asking (Iridis's dialog), or prompting (the platform's unsaved-files prompt), with a
  number. While one is under way, a new Quit, ×, Open Folder or Refresh Project is dropped
  and logged; the open question stays in front (the dialogs are modal). Nothing else runs
  for it: no session write, no wait for saves.
- It ends when the question is answered (each button ends it before the dialog closes),
  when the dialog closes by Esc, Enter or a click outside (`on_close`: as Cancel), when the
  platform's prompt answers or goes, or when nothing needed asking.
- Two guards keep it from holding later ones back: an "asking" with no dialog open in the
  window is over, and a count that has not come back within 10 s is over. An earlier
  question's late answer cannot end a later one (the numbers differ).
- On macOS a quit from outside Iridis while one is under way is told no at once (ADR 1280).

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. One guard for every way of leaving; repeats dropped (chosen)** | Repeats cost nothing | One question at a time | The open one stays in front | A repeat during a stuck count waits up to 10 s |
| B. Close the open question and ask again | A second count and session write | The newer way wins | A flicker | The first question's answer may already be running |
| C. Guard only Quit and the × | — | Open Folder still stacks on the quit question | — | — |
| D. Leave it | Two session writes | Two stacked dialogs; answers act on stale state | — | — |

## Tests
- Journey `leave-asks-first`, part 3: with `sleep 600` in the terminal, Ctrl+Q asks; with
  the question open, the window's × and Open Folder (the `open-folder` driver command) log
  no further question; Quit then exits leaving no process. **Main:** failed, "2 more
  question(s) while the quit question was open".
- `workspace_leave::tests::one_way_of_leaving_at_a_time`: repeats while counting, asking
  and prompting are dropped; a late answer ends nothing; an unseen close and a lost count
  free the guard.
