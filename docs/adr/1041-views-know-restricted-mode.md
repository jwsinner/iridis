# 1041 — Views know Restricted Mode up front and offer the trust action

**Status:** accepted
**Date:** 2026-12-23 · **Decided by:** implementing agent for hardening batch F, under spec §13.0 · **Tickets:** hardening F, U-01, G9 · **Related:** ADRs 0455 (the trust dialog), 1022 (wording), 1043 (dock empty states)

## Context
In Restricted Mode the idle Debug view said "Debug the App" with a primary Debug button.
Only a click, which the start refused, turned it into "Trust This Folder to Debug": the
panel learned the trust state from the refusal (`he-todo-debug-restricted.png`). The Tests
view's Run All, Rerun Failed and Stop were drawn in the muted text colour, the same as a
label, so they looked enabled. A note under them said to trust the folder, with no way to
do it there.

Conventions:
- **VS Code's Restricted Mode:** views that need trust show the reason and a "Manage
  Workspace Trust" or "Trust" button in place of their actions. The Run and Debug view
  says "Running and debugging is disabled in Restricted Mode".
- **IntelliJ's safe mode:** the Run and Debug buttons are greyed out. The project's banner
  has "Trust Project…".
- **Xcode:** has no trust model.

## Alternatives

| Option | Developer experience | Risk |
|---|---|---|
| **A. Each view reads the trust it already holds: Debug's idle state is "Trust This Folder to Debug" with Trust Folder…; the Tests view shows Restricted Mode with a Trust Folder… button and draws its run buttons disabled (`opacity::DISABLED`); the Run dock's and Test Results' empty states offer Trust Folder… in place of Run All Tests** | the next step is in front of the user, as VS Code does | none: the trust grant was already in each service |
| B. Hide the run buttons in Restricted Mode | less clutter | the user does not learn the view can run tests |
| C. Keep the buttons, refuse on click with the trust dialog | one place for the rule | the bug as it is |

## Decision
A.
- **Debug:** the panel shows the trust state when there is no grant for the open folder
  and nothing has started (`Start::Idle` or a refused `Start::Untrusted`). A grant that
  arrives later clears a refused start back to Idle.
- **Tests view:** Run All, Rerun Failed and Stop use the disabled opacity when blocked.
  Their tooltip still gives the reason. A "Restricted Mode: the tree is read from files."
  line has a Trust Folder… button (the `TrustFolder` command).
- Nothing runs without trust (G9): the buttons open the same trust dialog as before.

## How to overrule
Remove the `start` override at the top of `DebugPanel::idle` and the `tests-trust` row
in `TestsNav::header`.
