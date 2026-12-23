# 0953 — The saved editor groups apply only when the saved tabs are restored, not with files named on the command line

**Status:** accepted
**Date:** 2026-12-23 · **Decided by:** implementing agent for hardening batch B, under spec §13.0 · **Tickets:** B-08, B-06, F-03a · **Related:** ADRs 0323, 0775, 0951

## Context
The `editor-groups` journey started Iridis with the folder and a file
(`iridis <folder> lib/sample_bank/money.ex`). It built three groups, pinned a tab, moved a
tab and closed a group, then quit and started again the same way. After the restart the
groups were `[money.ex*] >[money.ex]`, not `[money.ex*] >[money.ex money_test.exs
account.ex]`.

The cause is in `Workspace::open_folder` (`workspace.rs`), not in B-08's group code:
- B-06's rule (`Startup::restore_plan`): files named on the command line replace the
  session's tabs.
- But the session's layout, with its `editor-groups` line and entries, was still handed
  to `set_restore_groups`.
- The groups were rebuilt for files that were never opened. Each group kept only the
  command-line file, and the pin went to a file the user had not pinned in that group.
- That session was then saved again, so the old layout was lost.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. Apply the saved groups only when the restored tabs are the session's own (`groups_apply`); otherwise one group** | one comparison of two short lists | a pure helper with a unit test, in `workspace_session.rs` | the command line opens what it names, in one group, as before B-08 | none: the saved session is replaced only when the user changes something |
| B. Restore the session's tabs and groups, then add the command-line files | — | — | — | reverses B-06's decision that the command line replaces the session |
| C. Place the command-line file into the saved layout | — | guesswork about which group it belongs to | a split nobody asked for | — |

## Decision
A. `session_flow::groups_apply(session_tabs, root, tabs)` must hold before the layout and
entries go to `set_restore_groups`. The views (cursor and scroll) are still restored for
any file that has one.

The journey now restarts with the folder alone, which is what restores the groups. The
command-line case is covered by the unit test.

## Consequences
- Unit test `saved_groups_only_for_the_saved_tabs`.
- `editor-groups` passes: the restart restores `[money.ex*] >[money.ex money_test.exs account.ex]`.

## How to overrule
Pass `layout` and `s.entries` to `set_restore_groups` unconditionally in
`Workspace::open_folder`.
